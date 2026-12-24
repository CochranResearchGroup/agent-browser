"""Operator instructions and agent command dispatch stay on separate sides of the host."""
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from datetime import datetime
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import subprocess
from uuid import uuid4

from gateway import serve_command_connection

_STATUS = "status"
_IDENTIFIER = re.compile(r"[A-Za-z0-9_@.:-]{1,160}")
_GRANT_ID = re.compile(r"[a-f0-9]{32}")
_STATUS_TOPIC = r"(?:(?:effective )?sanitizer(?:'s)? status|(?:effective )?status of sanitizer)"
_STATUS_PROMPT = re.compile(
    r"(?:(?:please|can you|could you|would you) )?"
    rf"(?:show(?: me)?|check|tell me|report|read|get) (?:the )?{_STATUS_TOPIC}[.?!]?"
    rf"|(?:what is|what's) (?:the )?{_STATUS_TOPIC}[.?!]?"
    r"|is sanitizer (?:enabled|active|connected|running)[.?!]?"
)


def _identifier(value):
    return type(value) is str and _IDENTIFIER.fullmatch(value) is not None


def _refusal(reason):
    return {"refused": "delegation_" + reason}


def stable_time_bounds():
    """Read the trusted host's StableTime client independently of Sanitizer."""
    reading = json.loads(subprocess.run(
        ["stable-time", "time"], check=True, capture_output=True, timeout=3
    ).stdout)
    if (reading["bound"] != "finite"
            or reading["status"] not in ("qualified_live", "qualified_holdover")):
        raise ValueError("StableTime returned no qualified bounds")

    def bound(value, *, upper=False):
        whole, fraction = value.removesuffix("Z").split(".")
        if not value.endswith("Z") or not re.fullmatch(r"[0-9]{1,9}", fraction):
            raise ValueError("invalid StableTime UTC bound")
        seconds = int(datetime.fromisoformat(whole + "+00:00").timestamp())
        return seconds + int(upper and int(fraction) != 0)

    estimate = reading["estimate"]
    return bound(estimate["earliest_utc"]), bound(estimate["latest_utc"], upper=True)


def _status(session, authority, deliver):
    return session._command(["sanitizer", "status"], lambda response: deliver(
        {"result": {**response["result"], "authority": authority}}
        if "result" in response else response
    ))


def serve_operator_cli(connection, session):
    """Serve the host-created socketpair whose other end goes only to the human CLI.

    The authenticated host creates this connection and binds its exact session.
    Mount this on a connected descriptor, never on an agent-accessible listener.
    """
    def dispatch(argv, deliver):
        if argv != ["sanitizer", "status", "--operator"]:
            return deliver(_refusal("request_invalid"))
        return _status(session, "operator", deliver)

    serve_command_connection(connection, dispatch)


@dataclass(frozen=True)
class Binding:
    """Host admission identities. Session must identify an exact supervised target."""

    operator: str
    agent: str
    task: str
    session: str
    profile: str

    def __post_init__(self):
        if not all(map(_identifier, asdict(self).values())):
            raise ValueError("invalid delegation binding")


class DelegationStore:
    """Supervisor-owned SQLite journal. Clock returns qualified UTC bounds in seconds."""

    def __init__(self, database, *, clock=stable_time_bounds):
        self.database = Path(database)
        parent = self.database.parent.stat()
        if (not self.database.is_absolute() or parent.st_uid != os.geteuid()
                or parent.st_mode & 0o077):
            raise ValueError("private delegation database directory required")
        fd = os.open(self.database, os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_RDWR, 0o600)
        try:
            identity = os.fstat(fd)
            if (not stat.S_ISREG(identity.st_mode) or identity.st_uid != os.geteuid()
                    or identity.st_mode & 0o077):
                raise ValueError("private delegation database file required")
        finally:
            os.close(fd)
        self.clock = clock
        with self._transaction() as db:
            db.execute("""
                CREATE TABLE IF NOT EXISTS grants (
                    id TEXT PRIMARY KEY, operator TEXT NOT NULL, agent TEXT NOT NULL,
                    task TEXT NOT NULL, session TEXT NOT NULL, profile TEXT NOT NULL,
                    action TEXT NOT NULL, source TEXT NOT NULL, event TEXT NOT NULL,
                    issued_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
                    consumed INTEGER NOT NULL DEFAULT 0,
                    UNIQUE (operator, event)
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS audit (
                    seq INTEGER PRIMARY KEY, grant_id TEXT NOT NULL REFERENCES grants(id),
                    outcome TEXT NOT NULL
                )
            """)

    @contextmanager
    def _transaction(self):
        db = sqlite3.connect(self.database, isolation_level=None)
        db.row_factory = sqlite3.Row
        try:
            db.execute("PRAGMA foreign_keys=ON")
            db.execute("BEGIN IMMEDIATE")
            yield db
            db.commit()
        finally:
            db.close()

    def _now(self):
        try:
            lower, upper = self.clock()
            if not (type(lower) is int and type(upper) is int and 0 <= lower <= upper):
                raise ValueError("missing qualified clock bounds")
            return lower, upper
        except Exception:
            return None

    def issue(self, binding, action, source, event, deadline):
        """Accept only from trusted host code after authenticating the instruction."""
        if (not _identifier(event) or not _identifier(action) or type(deadline) is not int
                or source not in ("direct", "standing")):
            return None
        grant = uuid4().hex
        with self._transaction() as db:
            now = self._now()
            if now is None or now[1] >= deadline:
                return None
            issued, _ = now
            inserted = db.execute("""
                INSERT INTO grants (id, operator, agent, task, session, profile,
                                    action, source, event, issued_at, expires_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT (operator, event) DO NOTHING
            """, (grant, *asdict(binding).values(), action, source, event, issued, deadline))
            if inserted.rowcount != 1:
                return None
            self._record(db, grant, "issued")
            return grant

    @staticmethod
    def _record(db, grant, outcome):
        db.execute("INSERT INTO audit (grant_id, outcome) VALUES (?, ?)", (grant, outcome))

    def _lifetime_refusal(self, row):
        now = self._now()
        if now is None or now[0] < row["issued_at"]:
            return "clock_unavailable"
        if now[1] >= row["expires_at"]:
            return "expired"
        return None

    def claim(self, grant, binding, action):
        """Consume before dispatch, so an interrupted effect cannot be repeated."""
        if type(grant) is not str or _GRANT_ID.fullmatch(grant) is None:
            return "invalid"
        with self._transaction() as db:
            row = db.execute("SELECT * FROM grants WHERE id = ?", (grant,)).fetchone()
            if row is None or any(row[key] != value for key, value in asdict(binding).items()):
                return "missing"
            if row["action"] != action:
                return "outside_scope"
            if row["consumed"]:
                self._record(db, grant, "replayed")
                return "replayed"
            reason = self._lifetime_refusal(row)
            if reason is None:
                db.execute("UPDATE grants SET consumed = 1 WHERE id = ?", (grant,))
            self._record(db, grant, reason or "claimed")
            return reason

    def finish(self, grant, deliverable):
        with self._transaction() as db:
            row = db.execute("SELECT * FROM grants WHERE id = ?", (grant,)).fetchone()
            reason = self._lifetime_refusal(row) if deliverable else None
            self._record(db, grant, reason or ("completed" if deliverable else "withheld"))
            return reason

    def audit(self):
        """Host-only content-free records for the admitted action and lifetime."""
        with self._transaction() as db:
            return [dict(row) for row in db.execute("""
                SELECT g.id AS grantId, g.operator, g.agent, 'task' AS scope,
                       g.task, g.session, g.profile,
                       g.action, g.source, g.issued_at AS issuedAt, g.expires_at AS expiresAt,
                       a.outcome
                FROM audit a JOIN grants g ON g.id = a.grant_id ORDER BY a.seq
            """)]


class CodexIngress:
    """Call from the authenticated Codex front end, upstream of agent-visible inputs.

    Keep this object and its journal in the supervisor. No agent protocol operation
    accepts a provenance label or calls this entry point. The host supplies the
    canonical turn identity and prompt directly from its operator input handler.
    """

    def __init__(self, store, binding, *, task_deadline, standing_status=None):
        self._store = store
        self._binding = binding
        self._deadline = task_deadline
        self._standing = standing_status

    def operator_prompt(self, turn, prompt):
        if (type(prompt) is str and len(prompt) <= 180 and "\n" not in prompt
                and _STATUS_PROMPT.fullmatch(" ".join(prompt.lower().split()))):
            return self._store.issue(self._binding, _STATUS, "direct", turn, self._deadline)
        return None

    def task_started(self, event):
        """Activate an operator-enrolled standing policy on trusted host task start."""
        rule = self._standing
        if rule is None:
            return None
        binding = self._binding
        if (binding.operator, binding.agent, binding.profile) != (rule.operator, rule.agent, rule.profile):
            return None
        return self._store.issue(
            binding, _STATUS, "standing", event, min(self._deadline, rule.expires_at)
        )


@dataclass(frozen=True)
class StandingStatus:
    """Enrollment must come from the authenticated operator's host settings."""

    operator: str
    agent: str
    profile: str
    expires_at: int

    def __post_init__(self):
        if (not all(map(_identifier, (self.operator, self.agent, self.profile)))
                or type(self.expires_at) is not int):
            raise ValueError("invalid standing status binding")


class DelegatedSession:
    """Agent socket adapter. Agent-supplied arguments never select an identity."""

    def __init__(self, store, binding, session):
        if session.profile != binding.profile:
            raise ValueError("delegation profile does not match admitted session")
        self._store = store
        self._binding = binding
        self._session = session

    def command(self, argv):
        return self._command(argv, lambda response: response)

    def _command(self, argv, deliver):
        if type(argv) is not list or not argv or argv[0] != "sanitizer":
            return self._session._command(argv, deliver)
        if argv == ["sanitizer", "status"]:
            return _status(self._session, "self", deliver)
        if len(argv) != 4 or argv[:3] != ["sanitizer", "status", "--delegation-id"]:
            return deliver(_refusal("request_invalid"))
        if not self._session.has_supervisor_isolation():
            return deliver(_refusal("host_unavailable"))
        grant = argv[3]
        reason = self._store.claim(grant, self._binding, _STATUS)
        if reason is not None:
            return deliver(_refusal(reason))

        def finish(response):
            reason = self._store.finish(grant, "result" in response)
            return deliver(_refusal(reason) if reason else response)

        return _status(self._session, "delegated", finish)
