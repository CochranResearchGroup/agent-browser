"""Private custody for operator-selected originals, separate from browser observations."""

from dataclasses import dataclass
import json
import re
from threading import RLock
from typing import Callable, TYPE_CHECKING
from uuid import uuid4

from gateway import _allowed

if TYPE_CHECKING:
    from delegation import Binding


ORIGINAL_ACTION = "original-access"
_ID = re.compile(r"[a-f0-9]{32}")
_PROMPT = re.compile(r"grant access to original ([a-f0-9]{32})( to the task team)?")
_REFUSED = {"refused": "delegation_original_unavailable"}


def _original_id(value):
    return type(value) is str and _ID.fullmatch(value) is not None


@dataclass(eq=False)
class OriginalSeat:
    """One incident-capable supervisor admission, with a verified parent if any."""

    binding: "Binding"
    deadline: int
    parent: "OriginalSeat | None"
    ended: bool = False

    def team_root(self):
        seat = self
        while not seat.ended:
            if seat.parent is None:
                return seat
            seat = seat.parent
        return None


@dataclass(frozen=True)
class _Capture:
    source: OriginalSeat
    encoded: str
    current: Callable[[], bool]
    authorize: Callable[["Binding"], bool]


class OriginalAccess:
    """The grant journal holds only metadata. Captures stay in the live supervisor."""

    def __init__(self, store):
        self._store = store
        self._lock = RLock()
        self._captures = {}

    def offer(self, source, value, *, current, authorize):
        """Register one immutable capture from the trusted owner and its target check."""
        if not callable(authorize) or not _allowed(current):
            raise ValueError("current original custody required")
        encoded = json.dumps(value, allow_nan=False, ensure_ascii=True)
        # Leave room for the transport's response wrapper.
        if len(encoded) > 1_900_000:
            raise ValueError("original exceeds private transport limit")
        key = uuid4().hex
        with self._lock:
            if source.team_root() is None:
                raise ValueError("original task has ended")
            self._captures[key] = _Capture(source, encoded, current, authorize)
        return key

    def issue(self, source, event, prompt, deadline):
        request = _PROMPT.fullmatch(prompt)
        if request is None:
            return None
        target = request[1]
        grant = uuid4().hex
        binding = source.binding
        deadline = min(deadline, source.deadline)
        with self._lock:
            capture = self._captures.get(target)
        if capture is None or capture.source is not source or not _allowed(capture.current):
            return None
        with self._lock, self._store._transaction() as db:
            now = self._store.qualified_time()
            if (self._captures.get(target) is not capture or source.team_root() is None
                    or now is None or now[1] >= deadline):
                return None
            inserted = db.execute("""
                INSERT INTO grants (id, operator, agent, task, session, profile,
                                    action, source, event, issued_at, expires_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, 'direct', ?, ?, ?)
                ON CONFLICT (operator, event) DO NOTHING
            """, (grant, binding.operator, binding.agent, binding.task, binding.session,
                  binding.profile, ORIGINAL_ACTION, event, now[0], deadline))
            if inserted.rowcount != 1:
                return None
            db.execute("INSERT INTO original_grants (id, capture, team) VALUES (?, ?, ?)",
                       (grant, target, request[2] is not None))
            self._store._record(db, grant, "issued")
        return ["sanitizer", "original", target, "--delegation-id", grant]

    def revoke(self, binding, grant):
        """Revoke a grant within its exact trusted operator admission."""
        if not _original_id(grant):
            return False
        with self._lock, self._store._transaction() as db:
            changed = db.execute("""
                UPDATE original_grants SET revoked = 1
                WHERE id = ? AND revoked = 0 AND EXISTS (
                    SELECT 1 FROM grants WHERE id = ? AND operator = ? AND agent = ?
                      AND task = ? AND session = ? AND profile = ?
                )
            """, (grant, grant, binding.operator, binding.agent, binding.task,
                  binding.session, binding.profile))
            if changed.rowcount == 1:
                self._store._record(db, grant, "revoked")
                return True
        return False

    @staticmethod
    def _member(capture, recipient, team):
        root = recipient.team_root()
        return root is not None and (
            recipient is capture.source or team and root is capture.source.team_root()
        )

    def _qualified(self, db, row, recipient):
        reason = self._store._lifetime_refusal(row, deadline=recipient.deadline)
        if reason:
            self._store._record(db, row["id"], reason)
        return reason is None

    def _admission(self, recipient, target, grant):
        capture = self._captures.get(target)
        if capture is None:
            return None, None
        with self._store._transaction() as db:
            row = db.execute("""
                SELECT grants.*, original_grants.team, original_grants.revoked
                FROM grants JOIN original_grants USING (id) WHERE id = ? AND capture = ?
            """, (grant, target)).fetchone()
            if (row is None or row["revoked"] or not self._member(capture, recipient, row["team"])
                    or not self._qualified(db, row, recipient)):
                return None, None
        return capture, row

    def _record_release(self, recipient, capture, target, row, allowed):
        grant = row["id"]
        with self._store._transaction() as db:
            revoked = db.execute("SELECT revoked FROM original_grants WHERE id = ?", (grant,)).fetchone()[0]
            if (revoked or not allowed or self._captures.get(target) is not capture
                    or not self._member(capture, recipient, row["team"])):
                self._store._record(db, grant, "withheld")
                return False
            if not self._qualified(db, row, recipient):
                return False
            seq = self._store._record(db, grant, "authorized-delivery")
            db.execute("INSERT INTO original_readers VALUES (?, ?, ?)",
                       (seq, recipient.binding.agent, recipient.binding.session))
            return True

    def deliver(self, recipient, target, grant, deliver, *, admission):
        if not _original_id(target) or not _original_id(grant):
            return deliver(_REFUSED)
        with admission() as stamp, self._lock:
            if stamp is None:
                return deliver(_REFUSED)
            capture, row = self._admission(recipient, target, grant)
        if capture is None:
            return deliver(_REFUSED)
        # Source and recipient may use different runtimes. Check the source
        # without holding the recipient runtime or grant lock.
        allowed = _allowed(capture.authorize, recipient.binding) and _allowed(capture.current)
        with admission(expected=stamp) as current, self._lock:
            if not self._record_release(recipient, capture, target, row, allowed and current is not None):
                return deliver(_REFUSED)
            return deliver({"result": json.loads(capture.encoded)})

    def withdraw(self, source, outcome):
        with self._lock:
            source.ended = True
            targets = [key for key, capture in self._captures.items() if capture.source.team_root() is None]
            if not targets:
                return
            for key in targets:
                del self._captures[key]
            with self._store._transaction() as db:
                for key in targets:
                    for row in db.execute("""
                        UPDATE original_grants SET revoked = 1
                        WHERE capture = ? AND revoked = 0 RETURNING id
                    """, (key,)):
                        self._store._record(db, row["id"], outcome)
