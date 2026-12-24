"""Agent Browser's owner-bound preferences, stored outside executable generations."""
from contextlib import contextmanager
from dataclasses import dataclass
import os
from pathlib import Path
import re
import sqlite3
import stat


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

    def enabled(self, profile):
        return self.master and self.profiles.get(profile, self.default)

    def project(self, profiles):
        return {
            "revision": self.revision,
            "masterEnabled": self.master,
            "globalEnabled": self.default,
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

    def __init__(self, database, owner):
        self.database = Path(database)
        self.owner = owner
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

    def _snapshot(self, db):
        revision, master, default = self._read(db)
        profiles = {profile: bool(enabled) for profile, enabled in db.execute("SELECT * FROM profiles")}
        return SettingsSnapshot(revision, master, default, profiles)

    @contextmanager
    def snapshot(self):
        """Serialize delivery of a current observation with changes by any process."""
        with self._transaction() as db:
            yield self._snapshot(db)

    def change(self, change, *, source, agent=None, revision=None, authorize=None):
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
            next_revision = current.revision + 1
            db.execute("UPDATE preferences SET revision = ?", (next_revision,))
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
