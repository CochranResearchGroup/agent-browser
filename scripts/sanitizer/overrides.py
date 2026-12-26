"""Content-free, owner-bound temporary integration policy."""
from dataclasses import dataclass
from datetime import datetime
import json
import re
import subprocess


SCOPES = ("task", "session", "profile", "global")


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


def qualified_bounds(clock):
    try:
        lower, upper = clock()
    except Exception:
        return None
    if type(lower) is int and type(upper) is int and 0 <= lower <= upper:
        return lower, upper
    return None


def override_id(value):
    return type(value) is str and re.fullmatch(r"[a-f0-9]{32}", value) is not None


@dataclass(frozen=True)
class OverrideChange:
    enabled: bool
    scope: str = "task"

    def __post_init__(self):
        if type(self.enabled) is not bool or self.scope not in SCOPES:
            raise ValueError("invalid temporary override")

    @property
    def action(self):
        return f"override:{self.scope}:{'on' if self.enabled else 'off'}"

    @property
    def command(self):
        return ["sanitizer", "override", "on" if self.enabled else "off", self.scope]


@dataclass(frozen=True)
class ActiveOverride:
    id: str
    operator: str
    agent: str
    task: str
    session: str
    profile: str
    scope: str
    enabled: bool
    issued_at: int
    expires_at: int

    def matches(self, binding):
        if binding is None or (binding.operator, binding.agent) != (self.operator, self.agent):
            return False
        return self.scope == "global" or getattr(binding, self.scope) == getattr(self, self.scope)

    def project(self):
        return {
            "id": self.id,
            "operator": self.operator,
            "agent": self.agent,
            "scope": self.scope,
            "target": None if self.scope == "global" else getattr(self, self.scope),
            "enabled": self.enabled,
            "expiresAt": self.expires_at,
        }
