"""Agent Browser's owner-bound preferences, stored outside executable generations."""
from contextlib import contextmanager
from dataclasses import dataclass
import os
from pathlib import Path
import re
import sqlite3
import stat

from overrides import ActiveOverride, override_id, qualified_bounds, stable_time_bounds


def identifier(value):
    return type(value) is str and re.fullmatch(r"[A-Za-z0-9_@.:-]{1,160}", value) is not None


@dataclass(frozen=True)
class SettingsChange:
    setting: str
    value: str
    profile: str | None = None

    def __post_init__(self):
        if self.setting in ("master", "global"):
            if self.value in ("on", "off") and self.profile is None:
                return
        elif self.setting == "profile":
            if self.value in ("inherit", "enabled", "disabled") and identifier(self.profile):
                return
        raise ValueError("invalid Sanitizer setting")

    @property
    def action(self):
        return f"settings:{self.setting}:{self.value}"


@dataclass(frozen=True)
class SettingsSnapshot:
    revision: int
    master: bool
    default: bool
    profiles: dict
    overrides: tuple[ActiveOverride, ...] = ()
    override_clock_qualified: bool = True

    def enabled(self, profile):
        return self.master and self.profiles.get(profile, self.default)

    def temporary(self, binding):
        return next((item for item in reversed(self.overrides) if item.matches(binding)), None)

    def project(self, profiles):
        return {
            "revision": self.revision,
            "masterEnabled": self.master,
            "globalEnabled": self.default,
            "temporaryOverrides": [item.project() for item in self.overrides],
            "temporaryOverridesClockQualified": self.override_clock_qualified,
            "profiles": {
                profile: {
                    "configured": ("inherit" if profile not in self.profiles
                                   else "enabled" if self.profiles[profile] else "disabled"),
                    "effectiveEnabled": self.enabled(profile),
                }
                for profile in profiles
            },
        }


class SettingsDenied(ValueError):
    """A trusted authorization check refused an effect at commit admission."""


class SettingsStore:
    """One private store for the human owner's preferences and content-free audit."""

    def __init__(self, database, owner, *, clock=stable_time_bounds):
        self.database = Path(database)
        self.owner = owner
        self._clock = clock
        parent = self.database.parent.stat()
        if (not identifier(owner) or not self.database.is_absolute()
                or parent.st_uid != os.geteuid() or parent.st_mode & 0o077):
            raise ValueError("private settings directory and owner required")
        fd = os.open(self.database, os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_RDWR, 0o600)
        try:
            identity = os.fstat(fd)
            if (not stat.S_ISREG(identity.st_mode) or identity.st_uid != os.geteuid()
                    or identity.st_mode & 0o077):
                raise ValueError("private settings file required")
        finally:
            os.close(fd)
        with self._transaction() as db:
            db.execute("""
                CREATE TABLE IF NOT EXISTS preferences (
                    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                    owner TEXT NOT NULL,
                    revision INTEGER NOT NULL,
                    master INTEGER NOT NULL CHECK (master IN (0, 1)),
                    default_enabled INTEGER NOT NULL CHECK (default_enabled IN (0, 1))
                )
            """)
            db.execute("INSERT OR IGNORE INTO preferences VALUES (1, ?, 0, 1, 0)", (owner,))
            self._read(db)
            db.execute("""
                CREATE TABLE IF NOT EXISTS profiles (
                    id TEXT PRIMARY KEY,
                    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS settings_audit (
                    revision INTEGER PRIMARY KEY, operator TEXT NOT NULL,
                    agent TEXT, source TEXT NOT NULL, action TEXT NOT NULL, profile TEXT
                )
            """)

            db.execute("""
                CREATE TABLE IF NOT EXISTS temporary_overrides (
                    id TEXT PRIMARY KEY,
                    operator TEXT NOT NULL, agent TEXT NOT NULL, task TEXT NOT NULL,
                    session TEXT NOT NULL, profile TEXT NOT NULL, scope TEXT NOT NULL,
                    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
                    issued_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
                    revision INTEGER NOT NULL UNIQUE,
                    outcome TEXT, restored_revision INTEGER
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS ended_override_tasks (
                    agent TEXT NOT NULL, task TEXT NOT NULL,
                    PRIMARY KEY (agent, task)
                )
            """)

    @contextmanager
    def _transaction(self):
        db = sqlite3.connect(self.database, isolation_level=None)
        try:
            db.execute("BEGIN IMMEDIATE")
            yield db
            db.commit()
        finally:
            db.close()

    def _read(self, db):
        row = db.execute("SELECT owner, revision, master, default_enabled FROM preferences").fetchone()
        if row is None or row[0] != self.owner:
            raise ValueError("settings owner mismatch")
        return row[1], bool(row[2]), bool(row[3])

    def _next_revision(self, db):
        revision = self._read(db)[0] + 1
        db.execute("UPDATE preferences SET revision = ?", (revision,))
        return revision

    def _end_override(self, db, id_, outcome):
        found = db.execute("SELECT 1 FROM temporary_overrides WHERE id = ? AND outcome IS NULL",
                           (id_,)).fetchone()
        if found is not None:
            revision = self._next_revision(db)
            db.execute("UPDATE temporary_overrides SET outcome = ?, restored_revision = ? WHERE id = ?",
                       (outcome, revision, id_))

    def _active_overrides(self, db):
        rows = db.execute("""
            SELECT id, operator, agent, task, session, profile, scope, enabled, issued_at, expires_at
            FROM temporary_overrides WHERE outcome IS NULL ORDER BY revision
        """).fetchall()
        now = qualified_bounds(self._clock) if rows else None
        active = []
        qualified = True
        for row in rows:
            item = ActiveOverride(*row[:7], bool(row[7]), *row[8:])
            if now is None or now[0] < item.issued_at:
                qualified = False
                active.append(item)
            elif now[1] >= item.expires_at:
                self._end_override(db, item.id, "expired")
            else:
                active.append(item)
        return tuple(active), qualified

    def _snapshot(self, db):
        overrides, qualified = self._active_overrides(db)
        revision, master, default = self._read(db)
        profiles = {profile: bool(enabled) for profile, enabled in db.execute("SELECT * FROM profiles")}
        return SettingsSnapshot(revision, master, default, profiles, overrides, qualified)

    def _decision(self, db):
        """Revision of the latest settings change or revocation, ignoring automatic restoration."""
        return db.execute("""
            SELECT max(COALESCE((SELECT max(revision) FROM settings_audit), 0),
                       COALESCE((SELECT max(restored_revision) FROM temporary_overrides
                                 WHERE outcome = 'revoked'), 0))
        """).fetchone()[0]

    def decision(self):
        """Pin a delegated change to the operator decision it was issued against."""
        with self._transaction() as db:
            return self._decision(db)

    def _require_current(self, db, decision):
        if decision != self._decision(db):
            raise SettingsDenied("delegation_superseded")

    def activate_override(self, id_, binding, change, authorize, *, decision):
        """Commit a claimed host instruction while the admitted session stays isolated."""
        if not override_id(id_) or binding.operator != self.owner:
            return False
        with self._transaction() as db:
            ended = db.execute("SELECT 1 FROM ended_override_tasks WHERE agent = ? AND task = ?",
                               (binding.agent, binding.task)).fetchone()
            lifetime = authorize() if ended is None else None
            if lifetime is None:
                return False
            self._require_current(db, decision)
            issued, expires = lifetime
            now = qualified_bounds(self._clock)
            if now is None or now[0] < issued or now[1] >= expires:
                return False
            revision = self._next_revision(db)
            db.execute("""
                INSERT INTO temporary_overrides (
                    id, operator, agent, task, session, profile, scope, enabled,
                    issued_at, expires_at, revision
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """, (id_, binding.operator, binding.agent, binding.task, binding.session,
                  binding.profile, change.scope, change.enabled, issued, expires, revision))
            return True

    def end_task_overrides(self, binding, outcome):
        """Fence late redemption and restore the current preferences on trusted task exit."""
        if binding.operator != self.owner or outcome not in ("completed", "cancelled"):
            raise ValueError("invalid task restoration")
        with self._transaction() as db:
            db.execute("INSERT OR IGNORE INTO ended_override_tasks VALUES (?, ?)",
                       (binding.agent, binding.task))
            active, _ = self._active_overrides(db)
            for item in active:
                if (item.agent, item.task) == (binding.agent, binding.task):
                    self._end_override(db, item.id, outcome)

    def revoke_override(self, id_, *, revision=None):
        """Restore the current preferences, serialized with final delivery."""
        if not override_id(id_):
            raise ValueError("invalid override ID")
        with self._transaction() as db:
            current = self._snapshot(db)
            if revision is not None and revision != current.revision:
                return None
            self._end_override(db, id_, "revoked")
            return self._snapshot(db)

    def override_audit(self):
        """Host-only authorization and verified overlay removal without browser content."""
        with self._transaction() as db:
            self._active_overrides(db)
            db.row_factory = sqlite3.Row
            return [dict(row) for row in db.execute("""
                SELECT id, operator, agent, task, session, profile, scope, enabled,
                       issued_at, expires_at, revision,
                       COALESCE(outcome, 'active') AS outcome, restored_revision
                FROM temporary_overrides ORDER BY revision
            """)]

    @contextmanager
    def snapshot(self):
        """Serialize delivery of a current observation with changes by any process."""
        with self._transaction() as db:
            yield self._snapshot(db)

    def change(self, change, *, source, agent=None, revision=None, authorize=None,
               decision=None):
        if source not in ("dashboard", "cli", "codex") or (
            source == "codex" and not identifier(agent)
        ):
            raise ValueError("unauthorized settings source")
        with self._transaction() as db:
            current = self._snapshot(db)
            if revision is not None and revision != current.revision:
                return None
            if authorize is not None and (reason := authorize()) is not None:
                raise SettingsDenied(reason)
            if source == "codex":
                self._require_current(db, decision)
            if change.setting == "profile":
                if change.value == "inherit":
                    db.execute("DELETE FROM profiles WHERE id = ?", (change.profile,))
                else:
                    db.execute("""
                        INSERT INTO profiles VALUES (?, ?)
                        ON CONFLICT (id) DO UPDATE SET enabled = excluded.enabled
                    """, (change.profile, change.value == "enabled"))
            elif change.setting == "master":
                db.execute("UPDATE preferences SET master = ?", (change.value == "on",))
            else:
                db.execute("UPDATE preferences SET default_enabled = ?", (change.value == "on",))
            next_revision = self._next_revision(db)
            db.execute("INSERT INTO settings_audit VALUES (?, ?, ?, ?, ?, ?)",
                       (next_revision, self.owner, agent, source, change.action, change.profile))
            return self._snapshot(db)


def parse_change(args):
    """CLI policy commands share the same strict value grammar as the dashboard."""
    try:
        if len(args) == 2 and args[0] in ("master", "global"):
            return SettingsChange(*args)
        if len(args) == 3 and args[0] == "profile":
            return SettingsChange("profile", args[2], args[1])
    except (TypeError, ValueError):
        pass
    return None
