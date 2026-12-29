"""Operator instructions and agent command dispatch stay on separate sides of the host."""
from contextlib import contextmanager
from dataclasses import asdict, dataclass
import os
from pathlib import Path
import re
import sqlite3
import stat
from uuid import uuid4

from gateway import serve_command_connection
from originals import ORIGINAL_ACTION, OriginalAccess, OriginalSeat
from overrides import (
    MAX_SUSPENSION_SECONDS, SCOPES, OverrideChange, qualified_bounds,
    stable_time_bounds, suspension_seconds,
)
from settings import SettingsChange, SettingsDenied, parse_change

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


def _status(session, authority, deliver):
    return session._command(["sanitizer", "status"], lambda response: deliver(
        {"result": {**response["result"], "authority": authority}}
        if "result" in response else response
    ))


def serve_operator_cli(connection, session=None, *, settings=None):
    """Serve the host-created socketpair whose other end goes only to the human CLI.

    The authenticated host creates this connection and binds its exact session.
    Mount this on a connected descriptor, never on an agent-accessible listener.
    """
    def dispatch(argv, deliver):
        if argv == ["sanitizer", "status", "--operator"] and session is not None:
            return _status(session, "operator", deliver)
        if settings is not None and type(argv) is list:
            if argv == ["sanitizer", "overrides", "--operator"]:
                response = settings.read()
                if "result" in response:
                    response = {"result": {
                        key: response["result"][key] for key in
                        ("revision", "temporaryOverrides", "temporaryOverridesClockQualified",
                         "globalSuspension")
                    }}
                return deliver(response)
            if argv == ["sanitizer", "overrides", "activity", "--operator"]:
                response = settings.read()
                if "result" in response:
                    response = {"result": {"activity": response["result"]["activity"]}}
                return deliver(response)
            if (len(argv) == 5 and argv[:3] == ["sanitizer", "overrides", "suspend"]
                    and argv[-1] == "--operator"):
                return deliver(settings.suspend_global(suspension_seconds(argv[3]), source="cli"))
            if (len(argv) == 5 and argv[:3] == ["sanitizer", "overrides", "revoke"]
                    and argv[-1] == "--operator"):
                return deliver(settings.revoke_override(argv[3]))
        if (settings is not None and type(argv) is list and len(argv) >= 3
                and argv[:2] == ["sanitizer", "settings"] and argv[-1] == "--operator"):
            if len(argv) == 3:
                return deliver(settings.read())
            change = parse_change(argv[2:-1])
            if change is not None:
                return deliver(settings.apply(change, source="cli"))
        return deliver(_refusal("request_invalid"))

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
                    decision INTEGER, superseded INTEGER NOT NULL DEFAULT 0,
                    UNIQUE (operator, event)
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS audit (
                    seq INTEGER PRIMARY KEY, grant_id TEXT NOT NULL REFERENCES grants(id),
                    outcome TEXT NOT NULL
                )
            """)

            db.execute("""
                CREATE TABLE IF NOT EXISTS original_grants (
                    id TEXT PRIMARY KEY REFERENCES grants(id),
                    capture TEXT NOT NULL, team INTEGER NOT NULL, revoked INTEGER NOT NULL DEFAULT 0
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS original_readers (
                    seq INTEGER PRIMARY KEY REFERENCES audit(seq), agent TEXT NOT NULL,
                    session TEXT NOT NULL
                )
            """)
        self.originals = OriginalAccess(self)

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

    def qualified_time(self):
        return qualified_bounds(self.clock)

    def issue(self, binding, action, source, event, deadline, *, decision=None):
        """Accept only from trusted host code after authenticating the instruction.

        A change to protection carries the operator decision current at issue. A
        newer decision then supersedes it, whenever the agent chooses to redeem it.
        """
        if (not _identifier(event) or not _identifier(action) or type(deadline) is not int
                or source not in ("direct", "standing")
                or (action != _STATUS and type(decision) is not int)):
            return None
        grant = uuid4().hex
        with self._transaction() as db:
            now = self.qualified_time()
            if now is None or now[1] >= deadline:
                return None
            issued, _ = now
            inserted = db.execute("""
                INSERT INTO grants (id, operator, agent, task, session, profile,
                                    action, source, event, issued_at, expires_at, decision)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT (operator, event) DO NOTHING
            """, (grant, *asdict(binding).values(), action, source, event, issued, deadline, decision))
            if inserted.rowcount != 1:
                return None
            if source == "direct" and action != _STATUS:
                self._supersede_earlier(db, grant, binding, action)
            self._record(db, grant, "issued")
            return grant

    @staticmethod
    def _supersede_earlier(db, grant, binding, action):
        """Only temporary overrides for different agents are independent instructions."""
        db.execute("""
            UPDATE grants SET superseded = 1
            WHERE id != ? AND operator = ? AND action NOT IN (?, ?)
              AND (agent = ? OR action LIKE 'settings:%' OR ? LIKE 'settings:%'
                   OR action LIKE 'suspend-global:%' OR ? LIKE 'suspend-global:%')
        """, (grant, binding.operator, _STATUS, ORIGINAL_ACTION, binding.agent, action, action))

    @staticmethod
    def _record(db, grant, outcome):
        return db.execute("INSERT INTO audit (grant_id, outcome) VALUES (?, ?)", (grant, outcome)).lastrowid

    def _lifetime_refusal(self, row, *, deadline=None):
        if row["superseded"]:
            return "superseded"
        now = self.qualified_time()
        if now is None or now[0] < row["issued_at"]:
            return "clock_unavailable"
        expires = row["expires_at"]
        if now[1] >= (expires if deadline is None else min(expires, deadline)):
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
            if row["action"] != action or action == ORIGINAL_ACTION:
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

    def effect_refusal(self, grant):
        """Recheck the claimed instruction immediately before a durable write."""
        with self._transaction() as db:
            row = db.execute("SELECT * FROM grants WHERE id = ?", (grant,)).fetchone()
            reason = self._lifetime_refusal(row)
            return "delegation_" + reason if reason else None

    def decision(self, grant):
        """Return the operator decision this instruction was issued against."""
        with self._transaction() as db:
            return db.execute("SELECT decision FROM grants WHERE id = ?", (grant,)).fetchone()[0]

    def claimed_lifetime(self, grant):
        with self._transaction() as db:
            row = db.execute("SELECT * FROM grants WHERE id = ?", (grant,)).fetchone()
            if row is not None and row["consumed"] and self._lifetime_refusal(row) is None:
                return row["issued_at"], row["expires_at"]
            return None

    def finish_effect(self, grant, applied):
        with self._transaction() as db:
            self._record(db, grant, "completed" if applied else "withheld")

    def audit(self):
        """Host-only content-free records for the admitted action and lifetime."""
        with self._transaction() as db:
            return [dict(row) for row in db.execute("""
                SELECT g.id AS grantId, g.operator, COALESCE(reader.agent, g.agent) AS agent,
                       CASE WHEN g.action LIKE 'override:%' THEN substr(g.action, 10, instr(substr(g.action, 10), ':') - 1)
                            WHEN g.action LIKE 'settings:profile:%' THEN 'profile'
                            WHEN g.action LIKE 'settings:%' OR g.action LIKE 'suspend-global:%'
                            THEN 'global' ELSE 'task' END AS scope,
                       g.task, COALESCE(reader.session, g.session) AS session, g.profile,
                       g.action, g.source, g.issued_at AS issuedAt, g.expires_at AS expiresAt,
                       a.outcome
                FROM audit a JOIN grants g ON g.id = a.grant_id
                LEFT JOIN original_readers reader ON reader.seq = a.seq ORDER BY a.seq
            """)]


class CodexIngress:
    """Call from the authenticated Codex front end, upstream of agent-visible inputs.

    Keep this object and its journal in the supervisor. No agent protocol operation
    accepts a provenance label or calls this entry point. The host supplies the
    canonical turn identity and prompt directly from its operator input handler.
    """

    def __init__(self, store, binding, *, task_deadline, standing_status=None, standing_override=None,
                 settings=None, original_source=None):
        """Supply only the authenticated host's exact original capture source."""
        if original_source is not None and (
            original_source._store is not store or original_source._binding != binding
        ):
            raise ValueError("original source does not match the delegating admission")
        if settings is not None and settings.owner != binding.operator:
            raise ValueError("settings do not match the delegating operator")
        self._store = store
        self._binding = binding
        self._deadline = task_deadline
        self._standing = standing_status
        self._standing_override = standing_override
        self._settings = settings
        self._original_source = None if original_source is None else original_source._original_seat

    def _issue(self, action, source, event, deadline, *, decision=None):
        if action != _STATUS:
            if self._settings is None:
                return None
            try:
                if decision is None:
                    decision = self._settings.decision()
            except (OSError, sqlite3.Error, ValueError):
                return None
        return self._store.issue(self._binding, action, source, event, deadline, decision=decision)

    def operator_prompt(self, turn, prompt):
        """Compatibility entry point for hosts forwarding a separately mapped grant ID."""
        command = self.authorized_command(turn, prompt)
        return command[-1] if command is not None else None

    def authorized_command(self, turn, prompt):
        """Return the exact single-use CLI command for an authenticated operator turn."""
        if type(prompt) is not str or len(prompt) > 180 or "\n" in prompt or "\r" in prompt:
            return None
        text = " ".join(prompt.lower().split())
        if _STATUS_PROMPT.fullmatch(text):
            command, action = ["sanitizer", "status"], _STATUS
        else:
            text = text.rstrip(".!").removeprefix("please ")
            if text.startswith("grant access to original "):
                if self._original_source is None or not _identifier(turn):
                    return None
                return self._store.originals.issue(self._original_source, turn, text, self._deadline)
            timed = re.fullmatch(
                r"(?:temporarily )?(?:disable|turn off) (?:the )?sanitizer globally"
                r" for ([1-9][0-9]{0,4}) (seconds?|minutes?|hours?)", text
            )
            task_deadline = re.fullmatch(
                r"temporarily (?:disable|turn off) (?:the )?sanitizer globally", text
            )
            if timed or task_deadline:
                now = self._store.qualified_time()
                if now is None:
                    return None
                if timed:
                    unit = timed[2].rstrip("s")
                    duration = int(timed[1]) * {"second": 1, "minute": 60, "hour": 3600}[unit]
                else:
                    duration = min(self._deadline - now[0], MAX_SUSPENSION_SECONDS)
                deadline = now[0] + duration
                if not 1 <= duration <= MAX_SUSPENSION_SECONDS or now[1] >= deadline:
                    return None
                command = ["sanitizer", "overrides", "suspend", str(duration), str(deadline)]
                action = f"suspend-global:{duration}:{deadline}"
                grant = self._issue(action, "direct", turn, self._deadline)
                return [*command, "--delegation-id", grant] if grant is not None else None
            temporary = re.fullmatch(
                r"(?:temporarily )?(enable|disable|turn on|turn off) (?:the )?sanitizer"
                r"(?: (?:for (?:this |my |the )?(task|session|profile)|(globally for this agent)))?",
                text,
            )
            if temporary:
                scope = temporary[2] or ("global" if temporary[3] else "task")
                override = OverrideChange(temporary[1] in ("enable", "turn on"), scope)
                command, action = override.command, override.action
            else:
                change = self._operator_setting(text)
                if change is None:
                    return None
                target = [change.profile] if change.profile is not None else []
                command = ["sanitizer", "settings", change.setting, *target, change.value]
                action = change.action
        grant = self._issue(action, "direct", turn, self._deadline)
        return [*command, "--delegation-id", grant] if grant is not None else None

    def revoke_original(self, grant):
        """Accept only from the already authenticated operator ingress."""
        return self._store.originals.revoke(self._binding, grant)

    def _operator_setting(self, text):
        master = re.fullmatch(r"turn (on|off) (?:the )?sanitizer master switch", text)
        if master:
            return SettingsChange("master", master[1])
        explicitly_global = re.fullmatch(r"(enable|disable|turn on|turn off) (?:the )?sanitizer globally", text)
        if explicitly_global:
            return SettingsChange("master", "on" if explicitly_global[1] in ("enable", "turn on") else "off")
        default = re.fullmatch(r"set (?:the )?sanitizer global default to (enabled|disabled)", text)
        if default:
            return SettingsChange("global", "on" if default[1] == "enabled" else "off")
        profile = re.fullmatch(r"set sanitizer for my profile to (inherit|always enabled|always disabled)", text)
        if profile:
            return SettingsChange("profile", profile[1].removeprefix("always "), self._binding.profile)
        return None

    def _standing_grant(self, rule, action, event, *, decision=None):
        binding = self._binding
        if (binding.operator, binding.agent, binding.profile) != (rule.operator, rule.agent, rule.profile):
            return None
        return self._issue(action, "standing", event, min(self._deadline, rule.expires_at),
                           decision=decision)

    def task_started(self, event):
        """Activate an operator-enrolled standing policy on trusted host task start."""
        return self._standing_grant(self._standing, _STATUS, event) if self._standing else None

    def task_started_override(self, event):
        """Return the exact override command from an enrolled, trusted task-start event."""
        rule = self._standing_override
        decision = None
        if rule is None and self._settings is not None:
            try:
                configured = self._settings.standing_override(self._binding.profile)
            except (OSError, sqlite3.Error, ValueError):
                return None
            if configured is not None:
                enabled, decision = configured
                rule = StandingOverride(self._binding.operator, self._binding.agent,
                                        self._binding.profile, self._deadline, OverrideChange(enabled))
        if type(rule) is not StandingOverride:
            return None
        grant = self._standing_grant(rule, rule.change.action, event, decision=decision)
        return [*rule.change.command, "--delegation-id", grant] if grant is not None else None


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


@dataclass(frozen=True)
class StandingOverride(StandingStatus):
    """Enroll the exact temporary change from the operator's trusted host settings."""

    change: OverrideChange

    def __post_init__(self):
        super().__post_init__()
        if type(self.change) is not OverrideChange:
            raise ValueError("invalid standing override change")


class DelegatedSession:
    """Agent socket adapter. Agent-supplied arguments never select an identity."""

    def __init__(self, store, binding, session, *, settings=None, parent=None, task_deadline=None):
        if session.profile != binding.profile:
            raise ValueError("delegation profile does not match admitted session")
        self._store = store
        self._binding = binding
        self._session = session
        if settings is not None and (settings.owner != binding.operator
                                     or not session.uses_settings(settings.store)):
            raise ValueError("settings do not match the delegated runtime and owner")
        self._settings = settings
        self._original_seat = None
        self._ancestors = ()
        if parent is not None:
            if (type(parent) is not DelegatedSession or settings is None
                    or parent._settings is not settings or parent._store is not store
                    or (parent._binding.operator, parent._binding.task) != (binding.operator, binding.task)
                    or binding in (parent._binding, *parent._ancestors)
                    or not parent._session.has_supervisor_isolation()
                    or not session.has_supervisor_isolation()):
                raise ValueError("verified same-task parent admission required")
            self._ancestors = (parent._binding, *parent._ancestors)
        if settings is not None:
            session.bind_override_identity(binding, ancestors=self._ancestors)
        if type(task_deadline) is int and (parent is None or parent._original_seat is not None):
            seat = OriginalSeat(binding, task_deadline, None if parent is None else parent._original_seat)
            if session.register_original_containment(
                    lambda reason: self._store.originals.withdraw(seat, reason)):
                self._original_seat = seat

    def offer_original(self, value, *, current, authorize):
        """Only the trusted supervisor can register an approved, bound capture."""
        with self._session.original_operation() as admitted:
            if self._original_seat is None or admitted is None:
                raise ValueError("private originals require an isolated incident-capable admission")

            def current_source():
                return self._session.has_supervisor_isolation() and current()

            return self._store.originals.offer(
                self._original_seat, value, current=current_source, authorize=authorize,
            )

    def task_finished(self, outcome):
        """Withdraw admission and reconcile all overrides issued for this task."""
        if outcome not in ("completed", "cancelled"):
            raise ValueError("invalid task outcome")
        try:
            if self._original_seat is not None:
                self._store.originals.withdraw(self._original_seat, outcome)
        finally:
            self._session.close()
            if self._settings is not None:
                self._settings.store.end_task_overrides(self._binding, outcome)

    def close(self):
        """Listener exit withdraws its task and cancels any remaining overrides."""
        self.task_finished("cancelled")

    def command(self, argv):
        return self._command(argv, lambda response: response)

    def _command(self, argv, deliver):
        if type(argv) is not list or not argv or argv[0] != "sanitizer":
            return self._session._command(argv, deliver)
        if argv == ["sanitizer", "status"]:
            return _status(self._session, "self", deliver)
        if (len(argv) == 5 and argv[:2] == ["sanitizer", "original"]
                and argv[3] == "--delegation-id"):
            if self._original_seat is not None:
                return self._store.originals.deliver(
                    self._original_seat, argv[2], argv[4], deliver,
                    admission=self._session.original_operation,
                )
            return deliver(_refusal("original_unavailable"))
        change = override = suspension = None
        if argv == ["sanitizer", "settings"] or len(argv) < 4 or argv[-2] != "--delegation-id":
            return deliver(_refusal("request_invalid"))
        if argv[:2] == ["sanitizer", "settings"]:
            change = parse_change(argv[2:-2])
            if change is None:
                return deliver(_refusal("request_invalid"))
            if change.profile is not None and change.profile != self._binding.profile:
                return deliver(_refusal("outside_scope"))
            if self._settings is None:
                return deliver(_refusal("host_unavailable"))
        elif argv[:2] == ["sanitizer", "override"]:
            if (len(argv) != 6 or argv[2] not in ("on", "off")
                    or argv[3] not in SCOPES):
                return deliver(_refusal("request_invalid"))
            if self._settings is None:
                return deliver(_refusal("host_unavailable"))
            override = OverrideChange(argv[2] == "on", argv[3])
        elif argv[:3] == ["sanitizer", "overrides", "suspend"]:
            if (len(argv) != 7 or (seconds := suspension_seconds(argv[3])) is None
                    or type(argv[4]) is not str or not re.fullmatch(r"[0-9]{1,12}", argv[4])):
                return deliver(_refusal("request_invalid"))
            if self._settings is None:
                return deliver(_refusal("host_unavailable"))
            suspension = (seconds, int(argv[4]))
        elif len(argv) != 4 or argv[:2] != ["sanitizer", "status"]:
            return deliver(_refusal("request_invalid"))
        if not self._session.has_supervisor_isolation():
            return deliver(_refusal("host_unavailable"))
        grant = argv[-1]
        action = (change or override).action if change or override else _STATUS
        if suspension is not None:
            action = f"suspend-global:{suspension[0]}:{suspension[1]}"
        reason = self._store.claim(grant, self._binding, action)
        if reason is not None:
            return deliver(_refusal(reason))

        if override:
            with self._session.isolated_operation() as isolated:
                def authorize():
                    if self._session.has_supervisor_isolation():
                        return self._store.claimed_lifetime(grant)
                    return None

                refusal = _refusal("override_unavailable")
                try:
                    created = isolated and self._settings.store.activate_override(
                        grant, self._binding, override, authorize,
                        decision=self._store.decision(grant),
                    )
                except SettingsDenied as denial:
                    created, refusal = False, {"refused": str(denial)}
            self._store.finish_effect(grant, created)
            if not created:
                return deliver(refusal)
            return deliver({"result": {
                "authority": "delegated",
                "action": override.action,
                "overrideId": grant,
            }})

        if change or suspension:
            def authorize():
                reason = self._store.effect_refusal(grant)
                if reason is None and not self._session.has_supervisor_isolation():
                    reason = "delegation_host_unavailable"
                return reason

            with self._session.isolated_operation() as isolated:
                authority = dict(source="codex", agent=self._binding.agent, authorize=authorize,
                                 decision=self._store.decision(grant))
                if not isolated:
                    response = _refusal("host_unavailable")
                elif suspension is not None:
                    seconds, deadline = suspension
                    response = self._settings.suspend_global(seconds, deadline=deadline,
                                                             task=self._binding.task, **authority)
                else:
                    response = self._settings.apply(change, **authority)
            applied = "result" in response
            self._store.finish_effect(grant, applied)
            if applied:
                return deliver({"result": {
                    "authority": "delegated",
                    "action": action,
                    "revision": response["result"]["revision"],
                }})
            return deliver(response)

        def finish(response):
            reason = self._store.finish(grant, "result" in response)
            return deliver(_refusal(reason) if reason else response)

        return _status(self._session, "delegated", finish)
