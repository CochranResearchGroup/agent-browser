"""Local Codex producer for an exact supervisor-admitted Sanitizer task."""
from collections import deque
import json
import os
from pathlib import Path
import select
import socket
import stat
import struct
import subprocess
from tempfile import TemporaryDirectory
from threading import Lock
import time

from delegation import StandingStatus
from gateway import serve_command_connection
from settings import identifier
from trusted_host import HostedTask


_TOOL = "sanitizer_status"
_TOOL_SPEC = {
    "name": _TOOL,
    "description": "Read effective Sanitizer status for this supervised task.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": False},
}
_REFUSED = {"refused": True}
_MAX_SERVER_FRAME = 256 * 1024


def load_standing_status(path, binding):
    """Read one unambiguous, owner-provisioned standing enrollment for this task."""
    if path is None:
        return None
    path = Path(path)
    if not path.is_absolute():
        return None
    try:
        fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            directory = os.fstat(fd)
            if directory.st_uid != os.geteuid() or directory.st_mode & 0o077:
                return None
            source = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
            with os.fdopen(source, "rb") as stream:
                info = os.fstat(stream.fileno())
                if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                        or info.st_mode & 0o077 or info.st_nlink != 1):
                    return None
                contents = stream.read(16_385)
        finally:
            os.close(fd)
        if len(contents) > 16_384:
            return None
        document = json.loads(contents, object_pairs_hook=_unique_fields)
        if (type(document) is not dict or document.keys() != {"owner", "status"}
                or document["owner"] != binding.operator or type(document["status"]) is not list):
            return None
        authorizations = []
        for rule in document["status"]:
            if type(rule) is not dict or rule.keys() != {"agent", "profile", "expiresAt"}:
                return None
            authorizations.append(StandingStatus(
                document["owner"], rule["agent"], rule["profile"], rule["expiresAt"],
            ))
        matches = [rule for rule in authorizations
                   if (rule.agent, rule.profile) == (binding.agent, binding.profile)]
        return matches[0] if len(matches) == 1 else None
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        return None


def _unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("ambiguous standing status enrollment")
    return result


class OperatorPeer:
    """Pin the existing launch supervisor's independently authenticated operator process."""

    def __init__(self, operator, *, pid, uid):
        if not identifier(operator) or type(pid) is not int or pid <= 0 or type(uid) is not int or uid < 0:
            raise ValueError("invalid operator process binding")
        self.operator = operator
        self._credentials = (pid, uid)
        self._pidfd = os.pidfd_open(pid)
        self._lock = Lock()
        self._liveness = select.poll()
        self._liveness.register(self._pidfd, select.POLLIN)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        with self._lock:
            if self._pidfd is not None:
                self._liveness.unregister(self._pidfd)
                os.close(self._pidfd)
                self._pidfd = None

    def accepts(self, connection):
        with self._lock:
            if connection.family != socket.AF_UNIX or self._pidfd is None:
                return False
            try:
                raw = connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED,
                                            struct.calcsize("=iII"))
                pid, uid, _ = struct.unpack("=iII", raw)
                return (pid, uid) == self._credentials and not self._liveness.poll(0)
            except OSError:
                return False


class CodexStatusFrontend:
    """Relay verified operator input to a short, tool-only Codex App Server thread."""

    def __init__(self, task, operator, *, codex, cwd, env, launch_isolated):
        self.task = task
        self._operator = operator
        self._codex = Path(codex)
        self._cwd = Path(cwd)
        self._launch_isolated = launch_isolated
        if not self._codex.is_absolute() or not self._codex.is_file() or not os.access(self._codex, os.X_OK):
            raise ValueError("require an absolute reviewed Codex executable")
        self._codex = self._codex.resolve(strict=True)
        if not callable(launch_isolated):
            raise ValueError("require the supervisor's isolated Codex launcher")
        if not self._cwd.is_absolute() or not self._cwd.is_dir():
            raise ValueError("require a dedicated Codex working directory")
        self._codex_env = {"HOME": str(self._cwd), "CODEX_HOME": str(self._cwd), "PATH": os.defpath}
        self._codex_env.update({key: env[key] for key in ("PATH", "HOME", "CODEX_HOME", "LANG") if key in env})
        self._cli_env = {key: self._codex_env[key] for key in ("PATH", "LANG") if key in self._codex_env}
        self._identity = _executable_identity(self._codex)
        _check_codex_schema(self._codex, path=self._codex_env.get("PATH", os.defpath))

    @classmethod
    def admit(cls, journal, binding, session, *, binary, task_deadline, enrollment, operator,
              codex, cwd, env, launch_isolated, settings=None):
        """Resolve owner-enrolled standing status as part of one exact trusted admission."""
        if operator is not None and binding.operator != operator.operator:
            raise ValueError("operator does not own the task admission")
        standing = load_standing_status(enrollment, binding)
        task = HostedTask(journal, binding, session, binary=binary, task_deadline=task_deadline,
                          standing_status=standing, settings=settings)
        try:
            return cls(task, operator, codex=codex, cwd=cwd, env=env, launch_isolated=launch_isolated)
        except (OSError, RuntimeError, ValueError):
            task.close("cancelled")
            raise

    def run_standing_on_admission(self):
        """Called by the trusted launcher while the owning browser thread starts serving."""
        if not self.task.wait_ready(5):
            return None
        command = self.task.take_standing_command()
        if command is None:
            return None
        return self._run(command, "Show the effective Sanitizer status.")

    def serve_operator(self, listener, stop):
        """Serve the trusted launcher's private operator listener until the task stops."""
        if listener.family != socket.AF_UNIX:
            raise ValueError("operator listener must be a Unix socket")
        listener.settimeout(0.2)
        while not stop.is_set():
            try:
                connection, _ = listener.accept()
            except TimeoutError:
                continue
            with connection:
                self.serve_operator_turn(connection)

    def serve_operator_turn(self, connection):
        """Handle one direct operator turn from the pinned Unix peer."""
        def dispatch(turn, deliver):
            if self._operator is None or not self._operator.accepts(connection):
                return deliver(_REFUSED)
            command = self.task.authorize_turn(turn, authenticated_operator=self._operator.operator)
            return deliver(self._run(command, turn[1]) if command is not None else _REFUSED)

        try:
            if self._operator is not None and self._operator.accepts(connection):
                serve_command_connection(connection, dispatch)
            else:
                connection.sendall(b'{"refused":true}\n')
        except (OSError, ValueError, RecursionError):
            return

    def _run(self, command, prompt):
        try:
            # Only the authenticated host parser can supply this exact command.
            # Operator controls work offline and never enter a model turn.
            if (len(command) >= 6 and command[0] == "sanitizer" and command[1] in ("settings", "override", "overrides")
                    and command[-2] == "--delegation-id"):
                applied = self._redeem(command)
                if type(applied) is dict and applied.get("authority") == "delegated":
                    return {"result": {"authority": "delegated", "applied": True}}
                return _REFUSED
            if command[:3] != ["sanitizer", "status", "--delegation-id"] or len(command) != 4:
                return _REFUSED
            if _executable_identity(self._codex) != self._identity:
                return _REFUSED
            with self._launch_isolated(
                [self._codex, "app-server", "--listen", "stdio://"],
                cwd=self._cwd, env=self._codex_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, bufsize=0, close_fds=True,
            ) as server:
                try:
                    result = _AppServer(server).turn(prompt, self._read_status, command)
                finally:
                    server.stdin.close()
                    try:
                        server.wait(timeout=1)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()
            return {"result": result} if result is not None else _REFUSED
        except (OSError, RuntimeError, ValueError, TypeError, KeyError, RecursionError,
                subprocess.TimeoutExpired):
            return _REFUSED

    def _redeem(self, command):
        with self.task.spawn_agent(command, env=self._cli_env, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL) as agent:
            try:
                response, _ = agent.communicate(timeout=5)
            except subprocess.TimeoutExpired:
                agent.kill()
                agent.communicate()
                return None
        if agent.returncode:
            return None
        reply = json.loads(response)
        if type(reply) is not dict:
            return None
        if reply.keys() == {"success", "data", "error"} and reply["success"] is True and reply["error"] is None:
            return reply["data"]
        return reply.get("result")

    def _read_status(self, command):
        payload = self._redeem(command)
        required = ("enabled", "inherited", "connected")
        if (type(payload) is not dict or payload.get("authority") != "delegated"
                or any(type(payload.get(field)) is not bool for field in required)):
            return None
        result = {field: payload[field] for field in (*required, "authority")}
        last_delivery = payload.get("lastDelivery")
        if "lastDelivery" in payload and (last_delivery is None or type(last_delivery) in (float, int)):
            result["lastDelivery"] = last_delivery
        protection = payload.get("protection")
        if protection in ("On", "Unavailable · Blocked", "Unavailable · Passing through", "Off"):
            result["protection"] = protection
        return result


def _executable_identity(path):
    info = path.stat()
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns)


def _check_codex_schema(executable, *, path):
    """Reject versions that could silently ignore the isolated tool-only mode."""
    with TemporaryDirectory(prefix="ab-codex-schema-") as directory:
        options = [executable, "app-server", "generate-json-schema", "--experimental", "--out", directory]
        try:
            subprocess.run(options, cwd=directory, env={"PATH": path, "HOME": directory,
                           "CODEX_HOME": directory}, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL, check=True, timeout=5)
            schemas = Path(directory) / "v2"
            start = json.loads((schemas / "ThreadStartParams.json").read_text())
            call = json.loads((schemas.parent / "DynamicToolCallParams.json").read_text())
            if (start["properties"]["isolatedDynamicTools"]["type"] != "boolean"
                    or "dynamicTools" not in start["properties"]
                    or not {"arguments", "threadId", "turnId", "tool"} <= set(call["required"])):
                raise ValueError("isolated dynamic tool mode unavailable")
        except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
            raise ValueError("review a Codex build that supports isolated dynamic tools") from error


class _AppServer:
    """One bounded stdio JSONL session with no operator or task authority on its pipes."""

    def __init__(self, child):
        self._stdout = child.stdout.fileno()
        self._stdin = child.stdin.fileno()
        self._until = time.monotonic() + 25
        self._line = bytearray()
        self._pending = deque(maxlen=16)

    def _ready(self, read, write):
        remaining = self._until - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("Codex transport deadline")
        readable, writable, _ = select.select(read, write, [], remaining)
        if not readable and not writable:
            raise TimeoutError("Codex transport deadline")

    def _send(self, frame):
        data = json.dumps(frame, allow_nan=False).encode() + b"\n"
        if len(data) > 4096:
            raise ValueError("oversized Codex input")
        self._ready([], [self._stdin])
        if os.write(self._stdin, data) != len(data):
            raise OSError("short Codex write")

    def _receive(self):
        while b"\n" not in self._line:
            self._ready([self._stdout], [])
            chunk = os.read(self._stdout, 8192)
            if not chunk or len(self._line) + len(chunk) > _MAX_SERVER_FRAME:
                raise ValueError("missing or oversized Codex frame")
            self._line.extend(chunk)
        line, _, self._line = self._line.partition(b"\n")
        message = json.loads(line)
        if type(message) is not dict:
            raise ValueError("invalid Codex frame")
        return message

    def _reject_request(self, message):
        self._send({"id": message["id"], "error": {
            "code": -32601, "message": "Only the current Sanitizer status call is available.",
        }})

    def _request(self, id_, method, params):
        self._send({"id": id_, "method": method, "params": params})
        while True:
            message = self._receive()
            incoming = message.get("method")
            if incoming is None and type(message.get("id")) is int and message["id"] == id_:
                if "error" in message or type(message.get("result")) is not dict:
                    raise ValueError("Codex rejected the request")
                return message["result"]
            if method == "turn/start" and incoming in ("item/tool/call", "turn/completed"):
                if len(self._pending) == self._pending.maxlen:
                    raise ValueError("too many pending Codex requests")
                self._pending.append(message)
            elif incoming is not None and "id" in message:
                self._reject_request(message)

    def turn(self, prompt, read_status, command):
        self._request(1, "initialize", {
            "clientInfo": {"name": "agent-browser-sanitizer", "version": "1.0.0"},
            "capabilities": {"experimentalApi": True},
        })
        self._send({"method": "initialized"})
        thread = self._request(2, "thread/start", {
            "ephemeral": True,
            "isolatedDynamicTools": True,
            "dynamicTools": [_TOOL_SPEC],
            "environments": [],
            "baseInstructions": "Answer the operator's Sanitizer status request.",
            "developerInstructions": "Call sanitizer_status once and report the returned status.",
        })["thread"]["id"]
        turn = self._request(3, "turn/start", {
            "threadId": thread,
            "input": [{"type": "text", "text": prompt, "text_elements": []}],
            "approvalPolicy": "never",
            "sandboxPolicy": {"type": "readOnly", "networkAccess": False},
        })["turn"]["id"]
        if not identifier(thread) or not identifier(turn):
            raise ValueError("invalid Codex thread or turn")
        result = None
        while True:
            message = self._pending.popleft() if self._pending else self._receive()
            name = message.get("method")
            params = message.get("params")
            if type(params) is not dict or params.get("threadId") != thread:
                if "id" in message and name is not None:
                    self._reject_request(message)
                continue
            if name == "turn/completed" and params["turn"]["id"] == turn:
                return result if params["turn"]["status"] == "completed" else None
            if name == "item/tool/call" and "id" in message:
                eligible = (params.get("turnId") == turn and params.get("tool") == _TOOL
                            and params.get("namespace") is None and params.get("arguments") == {}
                            and command is not None)
                if eligible:
                    authorized, command = command, None
                    result = read_status(authorized)
                output = result if eligible else None
                self._send({"id": message["id"], "result": {
                    "success": output is not None,
                    "contentItems": [] if output is None else [
                        {"type": "inputText", "text": json.dumps(output)}
                    ],
                }})
            elif "id" in message and name is not None:
                self._reject_request(message)
