"""Read the Sanitizer owner's deployment inventory from the trusted operator host."""

from contextlib import contextmanager
from dataclasses import dataclass
import json
import os
from pathlib import Path
import stat

from dependency import Consumer, Deployment, OwnerUnavailable, SharedState
from setup import SetupDiagnostics


_SCHEMA = "agent-browser.sanitizer-inventory.v1"
_MAX_INVENTORY = 65_536


@dataclass(frozen=True, repr=False)
class _Inventory(SharedState):
    asba_application: str
    editor_socket: Path | None
    service_uid: int | None


def host_setup_diagnostics(owner, *, inventory_path=None):
    """Bind operator diagnostics to an explicit, owner-provisioned inventory path."""
    if type(owner) is not str or not owner:
        raise ValueError("missing operator setup binding")
    if inventory_path is None:
        return SetupDiagnostics()
    return _HostSetup(owner, Path(inventory_path))


class _HostSetup:
    def __init__(self, owner, path):
        self.owner = owner
        self.path = path

    def status(self, *, integration_enabled):
        try:
            initial = _load_inventory(self.path, self.owner)
        except OwnerUnavailable:
            return SetupDiagnostics(snapshot=_unavailable).status(
                integration_enabled=integration_enabled,
            )

        def snapshots():
            yield initial
            while True:
                yield _load_inventory(self.path, self.owner)

        def editor_for(deployment):
            if deployment != initial.active:
                raise OwnerUnavailable
            return _production_editor(initial, self.owner)

        diagnostics = SetupDiagnostics(
            snapshot=snapshots().__next__, asba_application=initial.asba_application,
            editor_for=editor_for,
        )
        return diagnostics.status(integration_enabled=integration_enabled)


def _unavailable():
    raise OwnerUnavailable


def _production_editor(inventory, owner):
    # Keep editor dependencies optional for hosts without a compatible binding.
    from sanitizer_editor import Client

    path, uid = inventory.editor_socket, inventory.service_uid

    def socket_identity():
        info = path.lstat()
        if not stat.S_ISSOCK(info.st_mode) or info.st_uid != uid or info.st_mode & 0o007:
            raise OwnerUnavailable
        return info.st_dev, info.st_ino, info.st_uid, info.st_mode

    identity = socket_identity()
    client = Client(str(path), uid, owner)

    def connections(operation, *, environment):
        if (operation, environment) != ("connections", "production"):
            raise OwnerUnavailable
        result = client("connections", environment="production")
        if socket_identity() != identity:
            raise OwnerUnavailable
        return result

    return connections


def _load_inventory(path, owner):
    try:
        payload = _read_private(path)
        rows = json.loads(payload, object_pairs_hook=_unique_fields)
        _require_fields(rows, {"schema", "owner", "generation", "asbaApplication",
                               "active", "previous", "consumers"})
        if rows["owner"] != owner or rows["schema"] != _SCHEMA:
            raise OwnerUnavailable
        asba = _identifier(rows["asbaApplication"])
        generation = _integer(rows["generation"], minimum=0)
        active = rows["active"]
        editor, uid = None, None
        if active is not None:
            _require_fields(active, {"revision", "protocol", "editorSocket", "serviceUid"})
            editor = Path(_identifier(active["editorSocket"]))
            if not editor.is_absolute():
                raise OwnerUnavailable
            uid = _integer(active["serviceUid"], minimum=0)
        previous = rows["previous"]
        if previous is not None:
            _require_fields(previous, {"revision", "protocol"})

        if type(rows["consumers"]) is not list:
            raise OwnerUnavailable
        consumers = []
        for row in rows["consumers"]:
            _require_fields(row, {"name", "protocols"})
            if type(row["protocols"]) is not list or not row["protocols"]:
                raise OwnerUnavailable
            protocols = frozenset(_integer(value, minimum=1) for value in row["protocols"])
            consumers.append(Consumer(_identifier(row["name"]), protocols))
        if len({consumer.name for consumer in consumers}) != len(consumers):
            raise OwnerUnavailable

        return _Inventory(generation, _deployment(active), _deployment(previous),
                          tuple(sorted(consumers, key=lambda consumer: consumer.name)), asba, editor, uid)
    except (OSError, ValueError, RecursionError):
        raise OwnerUnavailable from None


def _read_private(path):
    if not path.is_absolute():
        raise OwnerUnavailable
    directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        info = os.fstat(directory)
        if info.st_uid != os.geteuid() or info.st_mode & 0o077:
            raise OwnerUnavailable
        fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                    or info.st_mode & 0o077 or info.st_nlink != 1):
                raise OwnerUnavailable
            payload = stream.read(_MAX_INVENTORY + 1)
            if len(payload) > _MAX_INVENTORY:
                raise OwnerUnavailable
            return payload
    finally:
        os.close(directory)


def _require_fields(value, fields):
    if type(value) is not dict or value.keys() != fields:
        raise OwnerUnavailable


def _unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise OwnerUnavailable
    return result


def _integer(value, *, minimum):
    if type(value) is not int or value < minimum:
        raise OwnerUnavailable
    return value


def _identifier(value):
    if type(value) is not str or not value.strip() or "\0" in value:
        raise OwnerUnavailable
    return value


def _deployment(value):
    if value is None:
        return None
    return Deployment(_identifier(value["revision"]), _integer(value["protocol"], minimum=1))


class _OperatorControls:
    """Compose the owner-bound setup and settings routes without a browser."""

    def __init__(self, owner, settings_path, profiles, inventory_path):
        from operator_status import OperatorSettings, OperatorSetup
        from settings import SettingsStore

        self.settings = OperatorSettings(SettingsStore(settings_path, owner), profiles=profiles)
        self.setup = OperatorSetup(
            owner, host_setup_diagnostics(owner, inventory_path=inventory_path),
            integration_enabled=self._integration_enabled,
        )

    def _integration_enabled(self):
        with self.settings.store.snapshot() as current:
            return current.master and (
                current.default or any(current.enabled(profile) for profile in self.settings.profiles)
            )

    def command(self, request):
        if type(request) is dict and request.get("action") == "settings":
            return self.settings.command(request)
        return self.setup.command(request)


def _socket_identity(path):
    entry = path.lstat()
    if not stat.S_ISSOCK(entry.st_mode) or entry.st_uid != os.geteuid():
        raise ValueError("operator listener path must be an owned Unix socket")
    return entry.st_dev, entry.st_ino


@contextmanager
def _private_listener(path, server_type, handler):
    """Reclaim a dead listener under a stable lock in its private directory."""
    import fcntl
    import socket

    lock_path = path.with_name(path.name + ".lock")
    flags = os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK
    fd = os.open(lock_path, flags, 0o600)
    try:
        lock = os.fstat(fd)
        if (not stat.S_ISREG(lock.st_mode) or lock.st_uid != os.geteuid()
                or lock.st_mode & 0o077 or lock.st_nlink != 1):
            raise ValueError("private operator listener lock required")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError("operator listener already active") from None
        try:
            stale = _socket_identity(path)
        except FileNotFoundError:
            pass
        else:
            # Also detect an older worker that does not hold the lock.
            with socket.socket(socket.AF_UNIX) as probe:
                probe.settimeout(1)
                try:
                    probe.connect(str(path))
                except ConnectionRefusedError:
                    if _socket_identity(path) != stale:
                        raise ValueError("operator listener changed during startup")
                    path.unlink()
                else:
                    raise ValueError("operator listener already active")

        with server_type(str(path), handler) as server:
            bound = _socket_identity(path)
            try:
                path.chmod(0o600)
                yield server
            finally:
                try:
                    if _socket_identity(path) == bound:
                        path.unlink()
                except (FileNotFoundError, ValueError):
                    pass
    finally:
        # Keep the lock file itself so all worker generations share one inode.
        os.close(fd)


@contextmanager
def _discovery_listener(diagnostics):
    """Publish only deployment availability, never a command or management channel."""
    import socketserver
    from threading import Thread

    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if not runtime:
        yield
        return
    directory = Path(runtime)
    info = directory.lstat()
    if (not directory.is_absolute() or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid() or info.st_mode & 0o077):
        raise ValueError("private runtime directory required")
    path = directory / "agent-browser-sanitizer-status.sock"

    class Discovery(socketserver.BaseRequestHandler):
        def handle(self):
            # No caller input, settings access, or operator identity crosses this boundary.
            result = diagnostics.status(integration_enabled=False)
            try:
                self.request.settimeout(1)
                self.request.sendall((result["installation"] + "\n").encode("ascii"))
            except OSError:
                pass

    # Serialize diagnostics independently of offline operator commands.
    with _private_listener(path, socketserver.UnixStreamServer, Discovery) as server:
        worker = Thread(target=server.serve_forever, args=(0.1,), daemon=True)
        worker.start()
        try:
            yield
        finally:
            server.shutdown()
            worker.join()


def _main():
    import argparse
    import signal
    import sqlite3
    import socketserver
    from threading import Event

    from gateway import serve_command_connection

    parser = argparse.ArgumentParser(description="Serve private Sanitizer setup and operator settings")
    parser.add_argument("--owner", required=True, help="authenticated dashboard owner")
    parser.add_argument("--operator-socket", type=Path, required=True)
    parser.add_argument("--settings", type=Path, required=True, help="absolute private settings database")
    parser.add_argument("--profile", action="append", default=[], help="trusted managed profile ID")
    parser.add_argument("--inventory", type=Path, help="absolute private Sanitizer owner inventory")
    args = parser.parse_args()

    path = args.operator_socket
    if not path.is_absolute():
        parser.error("operator socket must be absolute")
    parent = path.parent.lstat()
    if not stat.S_ISDIR(parent.st_mode) or parent.st_uid != os.geteuid() or parent.st_mode & 0o077:
        parser.error("private operator socket directory required")
    controls = _OperatorControls(args.owner, args.settings, args.profile, args.inventory)
    stop = Event()

    def dispatch(request, deliver):
        try:
            response = controls.command(request)
        except (OSError, sqlite3.Error, ValueError):
            response = {"refused": True}
        deliver(response)

    class Handler(socketserver.BaseRequestHandler):
        def handle(self):
            try:
                serve_command_connection(self.request, dispatch)
            except (OSError, ValueError):
                return

    def request_stop(_signum, _frame):
        stop.set()

    signal.signal(signal.SIGINT, request_stop)
    signal.signal(signal.SIGTERM, request_stop)
    # A crash between bind and chmod must leave an owner-only socket.
    os.umask(0o077)
    with (_private_listener(path, socketserver.ThreadingUnixStreamServer, Handler) as server,
          _discovery_listener(controls.setup.diagnostics)):
        # A slow shared management read must not block offline settings.
        server.daemon_threads = True
        server.timeout = 0.2
        while not stop.is_set():
            server.handle_request()


if __name__ == "__main__":
    _main()
