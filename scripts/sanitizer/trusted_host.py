"""Wire a supervisor-admitted task to the installed Agent Browser clients."""
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Lock

from delegation import CodexIngress, DelegatedSession
from gateway import serve

_SOCKET = "AGENT_BROWSER_SANITIZER_SOCKET"


class HostedTask:
    """Bind one authenticated operator's task to its exact supervised session.

    The trusted front end owns this object. It calls operator_prompt only from
    its authenticated operator input handler and supplies standing_status from
    independently authorized enrollment. Agent requests go only to the command
    listener. The supervisor must prevent access to other tasks, raw browser
    channels, and the authority journal independently of this transport.
    """

    def __init__(self, journal, binding, session, *, binary, task_deadline, standing_status=None):
        binary = Path(binary)
        if not binary.is_absolute() or not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("the trusted host requires an absolute installed executable")
        if type(task_deadline) is not int or not session.has_supervisor_isolation():
            raise ValueError("the trusted host requires isolated task admission and a deadline")
        self._binary = binary
        self._session = session
        self._agent = DelegatedSession(journal, binding, session)
        self._ingress = CodexIngress(journal, binding, task_deadline=task_deadline,
                                     standing_status=standing_status)
        self._stop = Event()
        self._ready = Event()
        self._lock = Lock()
        self._socket = None

    def operator_prompt(self, turn_id, text):
        """Map an authenticated operator turn to its single-use agent command."""
        with self._lock:
            if not self._stop.is_set() and self._session.has_supervisor_isolation():
                return self._ingress.authorized_command(turn_id, text)
        return None

    def task_started(self, event_id):
        """Apply enrolled standing status on an authenticated task-start event."""
        with self._lock:
            if not self._stop.is_set() and self._session.has_supervisor_isolation():
                grant = self._ingress.task_started(event_id)
                if grant is not None:
                    return ["sanitizer", "status", "--delegation-id", grant]
        return None

    def serve(self):
        """Run the command listener on the owning browser thread."""
        with TemporaryDirectory(prefix="ab-sanitizer-") as directory:
            with self._lock:
                if self._socket is not None or self._stop.is_set():
                    raise ValueError("task listener has already been started or closed")
                self._socket = Path(directory) / "agent.sock"
            try:
                serve(self._socket, self._agent, self._stop, ready=self._ready)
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
                self._agent.task_finished(outcome)
