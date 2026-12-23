"""Supervisor-owned session. Give the agent only its command socket."""
import json
import os
import socket
from dataclasses import dataclass, field
from pathlib import Path
from types import MappingProxyType


@dataclass(frozen=True)
class Policy:
    """Only the authenticated operator supplies integration settings."""
    enabled: bool = False
    profiles: dict = field(default_factory=dict)

    def __post_init__(self):
        if type(self.enabled) is not bool or type(self.profiles) is not dict:
            raise ValueError("invalid integration settings")
        if any(type(k) is not str or not k or type(v) is not bool
               for k, v in self.profiles.items()):
            raise ValueError("invalid profile override")
        object.__setattr__(self, "profiles", MappingProxyType(self.profiles.copy()))


class Session:
    """Bind one trusted profile and its existing ordinary command handler."""
    def __init__(self, profile, ordinary, *, policy=Policy(), host=None):
        if type(profile) is not str or not profile:
            raise ValueError("missing profile")
        self.profile = profile
        self.ordinary = ordinary
        self.configure(policy, host)

    def configure(self, policy, host=None):
        if type(policy) is not Policy:
            raise ValueError("invalid policy")
        self.inherited = self.profile not in policy.profiles
        self.enabled = policy.profiles.get(self.profile, policy.enabled)
        self.host = host if self.enabled else None

    def command(self, argv):
        try:
            if type(argv) is not list or not argv or any(type(s) is not str for s in argv):
                return {"refused": True}
            if argv == ["sanitizer", "status"]:
                connected = self.host is not None and self.host.connected() is True
                status = dict(enabled=self.enabled, inherited=self.inherited, connected=connected)
                if connected:
                    status.update(self.host.status())
                return {"result": status}
            if not self.enabled:
                return {"result": self.ordinary(argv)}
            if self.host is not None and self.host.connected() is True:
                result = self.host.dispatch(argv)
                if result is not None:
                    return {"result": result}
        except Exception:
            pass
        return {"refused": True}


def serve(path, session, stop):
    """Run on the bound browser thread in a supervisor-owned private directory."""
    path = Path(path)
    parent = path.parent.stat()
    if not path.is_absolute() or parent.st_uid != os.geteuid() or parent.st_mode & 0o077:
        raise ValueError("private socket directory required")
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
        server.bind(str(path))
        try:
            server.listen(8)
            server.settimeout(0.2)
            while not stop.is_set():
                try:
                    client, _ = server.accept()
                except TimeoutError:
                    continue
                with client:
                    client.settimeout(2)
                    try:
                        with client.makefile("rb") as source:
                            line = source.readline(65536)
                        if not line.endswith(b"\n"):
                            continue
                        response = session.command(json.loads(line))
                        payload = json.dumps(response, allow_nan=False).encode()
                        if len(payload) <= 2_000_000:
                            client.sendall(payload + b"\n")
                    except Exception:
                        continue
        finally:
            path.unlink(missing_ok=True)
