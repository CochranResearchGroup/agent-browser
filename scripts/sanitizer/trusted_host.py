"""Wire a supervisor-admitted task to the installed Agent Browser clients."""
from dataclasses import astuple
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Lock

from delegation import CodexIngress, DelegatedSession
from gateway import serve, serve_command_connection
from settings import identifier

_SOCKET = "AGENT_BROWSER_SANITIZER_SOCKET"


class HostedTask:
    """Bind one authenticated operator's task to its exact supervised session.

    The trusted front end owns this object and provides standing_status from
    independently authorized enrollment. Operator input uses a separately
    admitted connection. Agent requests go only to the command listener.
    Owner settings enrollment and verified parents come from that supervisor.
    The supervisor must prevent access to other tasks, raw browser channels,
    and the authority journal independently of this transport.
    """

    def __init__(self, journal, binding, session, *, binary, task_deadline, standing_status=None,
                 settings=None, parent=None):
        binary = Path(binary)
        if not binary.is_absolute() or not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("the trusted host requires an absolute installed executable")
        if type(task_deadline) is not int:
            raise ValueError("the trusted host requires a task deadline")
        self._binary = binary
        self._binding = binding
        self._operator = binding.operator
        self._admission_event = "start:" + sha256(json.dumps(astuple(binding)).encode()).hexdigest()
        self._standing_command = None
        if parent is not None and type(parent) is not HostedTask:
            raise ValueError("a trusted hosted parent is required")
        self._session = session
        self._agent = DelegatedSession(journal, binding, session, settings=settings,
                                       parent=parent._agent if parent is not None else None,
                                       task_deadline=task_deadline)
        self._ingress = CodexIngress(journal, binding, task_deadline=task_deadline,
                                     standing_status=standing_status,
                                     settings=settings.store if settings is not None else None,
                                     original_source=self._agent)
        self._stop = Event()
        self._ready = Event()
        self._lock = Lock()
        self._socket = None
        self._managed_spawn = None
        session.claim_hosted_admission()

    def serve_operator_turn(self, connection, *, authenticated_operator):
        """Accept one turn on a connected input channel held by the trusted front end.

        The front end authenticates the operator independently and supplies its
        canonical turn ID and raw input, before any agent processing. The returned
        command belongs in that task's private client. Never connect this handler
        to an agent-facing listener or derive the operator from framed input.
        """
        def dispatch(turn, deliver):
            command = self.authorize_turn(turn, authenticated_operator=authenticated_operator)
            return deliver({"result": command} if command is not None else {"refused": True})

        serve_command_connection(connection, dispatch)

    def authorize_turn(self, turn, *, authenticated_operator):
        """Authorize an already authenticated producer's input for this task."""
        if (authenticated_operator != self._operator
                or type(turn) is not list or len(turn) != 2
                or not identifier(turn[0]) or type(turn[1]) is not str):
            return None
        turn_id, prompt = turn
        event = "turn:" + sha256(turn_id.encode()).hexdigest()
        with self._lock:
            if (self._ready.is_set() and not self._stop.is_set()
                    and self._session.has_supervisor_isolation()):
                return self._ingress.authorized_command(event, prompt)
        return None

    def offer_original(self, value, *, authenticated_operator, current, authorize):
        """Hold an owner-selected capture on the private host for an explicit grant.

        The caller supplies the current exact capture binding and the independent
        permission check for each recipient. Neither comes from agent input.
        """
        with self._lock:
            if (authenticated_operator != self._operator
                    or not self._ready.is_set() or self._stop.is_set()):
                raise ValueError("active authenticated original owner required")
            return self._agent.offer_original(value, current=current, authorize=authorize)

    def revoke_original(self, grant, *, authenticated_operator):
        """Only the authenticated operator can revoke this task's original grant."""
        if authenticated_operator != self._operator:
            return False
        return self._ingress.revoke_original(grant)

    def contain_original_exposure(self):
        """Handle a trusted supervisor notice by quarantining the existing runtime."""
        return self._session.contain_original_exposure()

    def _on_listener_bound(self):
        with self._lock:
            if not self._stop.is_set() and self._session.has_supervisor_isolation():
                grant = self._ingress.task_started(self._admission_event)
                if grant is not None:
                    self._standing_command = ["sanitizer", "status", "--delegation-id", grant]
                override = self._ingress.task_started_override(self._admission_event + ":override")
                if override is not None:
                    self._agent.command(override)

    def take_standing_command(self):
        """Forward the enrolled command once, after this task's listener binds."""
        with self._lock:
            if not self._ready.is_set() or self._stop.is_set():
                return None
            command, self._standing_command = self._standing_command, None
            return command

    def bind_lifecycle(self, session, *, agent, task, session_id, spawn):
        """Attach this claim to its exact enrolled seat without opening a second listener.

        The trusted lifecycle supplies its isolated process launcher. Each
        launched executable must enter the same private XDG runtime as the task.
        """
        binding = self._binding
        if (session is not self._session or (agent, task, session_id) != (
                binding.agent, binding.task, binding.session) or not callable(spawn)):
            raise ValueError("trusted host does not match the managed task")
        with self._lock:
            if self._socket is not None or self._managed_spawn is not None or self._stop.is_set():
                raise ValueError("trusted host already bound or closed")
            self._managed_spawn = spawn
        try:
            self._on_listener_bound()
            self._ready.set()
        except Exception:
            self.close("cancelled")
            raise

    def redeem_lifecycle(self, argv, deliver):
        """Redeem only the delegated controls of the enrolled task."""
        if (not self._ready.is_set() or self._stop.is_set() or self._managed_spawn is None
                or len(argv) < 4 or argv[0] != "sanitizer"
                or argv[1] not in ("status", "settings", "override", "overrides")
                or argv[-2] != "--delegation-id"):
            return deliver({"refused": True})
        return self._agent._command(argv, deliver)

    def serve(self):
        """Run the command listener on the owning browser thread."""
        with TemporaryDirectory(prefix="ab-sanitizer-") as directory:
            with self._lock:
                if self._socket is not None or self._managed_spawn is not None or self._stop.is_set():
                    raise ValueError("task listener has already been started or closed")
                self._socket = Path(directory) / "agent.sock"
            try:
                serve(self._socket, self._agent, self._stop, ready=self._ready,
                      on_ready=self._on_listener_bound)
            finally:
                self.close("cancelled")

    def wait_ready(self, timeout):
        """Wait for a bound listener before launching CLI or stdio MCP."""
        return self._ready.wait(timeout) and not self._stop.is_set()

    def spawn_agent(self, argv, *, env, stdin=subprocess.DEVNULL, stdout=None, stderr=None):
        """Launch the pinned installed CLI or MCP with its host-owned connection."""
        with self._lock:
            if not self._ready.is_set() or self._stop.is_set():
                raise RuntimeError("the task command listener is unavailable")
            agent_env = {key: value for key, value in env.items()
                         if not key.startswith("AGENT_BROWSER_SANITIZER_")}
            if self._managed_spawn is not None:
                agent_env.pop("XDG_RUNTIME_DIR", None)
                return self._managed_spawn([self._binary, *argv], env=agent_env, stdin=stdin,
                                           stdout=stdout, stderr=stderr)
            agent_env[_SOCKET] = str(self._socket)
            return subprocess.Popen([self._binary, *argv], env=agent_env, stdin=stdin,
                                    stdout=stdout, stderr=stderr)

    def close(self, outcome):
        """Withdraw the task admission and stop its listener."""
        if outcome not in ("completed", "cancelled"):
            raise ValueError("invalid task outcome")
        with self._lock:
            if not self._stop.is_set():
                self._stop.set()
                self._standing_command = None
                self._agent.task_finished(outcome)
