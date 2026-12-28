"""Private supervisor protocol for native jobs in one admitted browser task."""
from collections import OrderedDict
from dataclasses import dataclass
import json
from pathlib import Path
import re
import secrets
from threading import RLock

from delegation import Binding
from gateway import serve


_REFUSED = {"refused": True}
_MAX_JOBS = 32
_MAX_RESULT_BYTES = 2_000_000


@dataclass
class _Job:
    argv: list[str] | None
    result: bytes | None = None
    generation: tuple[int, bool] | None = None
    host_fence: object = None


class ScheduledWork:
    """The supervisor supplies the exact task and current custody check.

    Only the native worker can reach this listener. Neither the caller's
    scheduling request nor a retained native job ID conveys authority to a
    different task. A worker restart may lose results and must never rerun them.
    """

    def __init__(self, session, binding, *, authorize):
        if type(binding) is not Binding or not callable(authorize):
            raise ValueError("verified scheduled task admission required")
        session.bind_override_identity(binding)
        self._session, self._binding, self._authorize = session, binding, authorize
        self._lock = RLock()
        self._jobs = OrderedDict()

    def serve(self, path, stop, *, ready=None):
        """Bind the supervisor-only socket on the browser's owning thread."""
        path = Path(path)
        serve(path, self, stop, ready=ready, on_ready=lambda: path.chmod(0o600))

    def _command(self, request, deliver):
        return self.dispatch(request, deliver)

    def _admitted(self):
        return self._authorize(self._binding)

    def dispatch(self, request, deliver):
        if type(request) is not dict:
            return deliver(_REFUSED)
        operation = request.get("operation")
        if operation == "schedule" and set(request) == {"operation", "session", "argv"}:
            argv = request["argv"]
            if request["session"] != self._binding.session or not _allowed_command(argv):
                return deliver(_REFUSED)
            return self._schedule(argv, deliver)
        if set(request) != {"operation", "ticket"}:
            return deliver(_REFUSED)
        ticket = request["ticket"]
        if type(ticket) is not str or re.fullmatch("[0-9a-f]{32}", ticket) is None:
            return deliver(_REFUSED)
        if operation == "execute":
            return self._execute(ticket, deliver)
        if operation == "retrieve":
            return self._retrieve(ticket, deliver)
        if operation == "inspect":
            with self._session.scheduled_policy(self._admitted) as policy, self._lock:
                if policy is not None and ticket in self._jobs:
                    return deliver({"result": True})
            return deliver(_REFUSED)
        if operation == "discard":
            with self._lock:
                job = self._jobs.get(ticket)
                if job is not None:
                    # Retain only the fact that the native queue knew this job.
                    job.argv = job.result = None
            return deliver({"result": True})
        return deliver(_REFUSED)

    def _schedule(self, argv, deliver):
        with self._session.scheduled_policy(self._admitted) as policy, self._lock:
            if policy is None or (policy[0][1] and argv[0] == "eval"):
                return deliver(_REFUSED)
            if len(self._jobs) == _MAX_JOBS:
                finished = next((key for key, job in self._jobs.items() if job.argv is None), None)
                if finished is None:
                    return deliver(_REFUSED)
                del self._jobs[finished]
            ticket = secrets.token_hex(16)
            self._jobs[ticket] = _Job(list(argv))
            try:
                return deliver({"result": {"ticket": ticket}})
            except Exception:
                del self._jobs[ticket]
                raise

    def _execute(self, ticket, deliver):
        with self._lock:
            job = self._jobs.get(ticket)
            if job is None or job.argv is None:
                return deliver(_REFUSED)
            # Burn the request before any browser effect. Timeout, policy
            # refusal, an error or a lost acknowledgement cannot replay it.
            argv, job.argv = job.argv, None

        def stage(result, generation, host_fence):
            try:
                payload = json.dumps(result, allow_nan=False).encode()
            except (ValueError, TypeError, OverflowError):
                return deliver(_REFUSED)
            if len(payload) > _MAX_RESULT_BYTES:
                return deliver(_REFUSED)
            with self._lock:
                if self._jobs.get(ticket) is not job:
                    return deliver(_REFUSED)
                job.result, job.generation, job.host_fence = payload, generation, host_fence
                return deliver({"result": True})

        return self._session._command(argv, deliver, identity_check=self._admitted, stage=stage)

    def _retrieve(self, ticket, deliver):
        with self._session.scheduled_policy(self._admitted) as policy, self._lock:
            job = self._jobs.get(ticket)
            if policy is None or job is None or job.result is None:
                return deliver(_REFUSED)
            generation, host = policy
            if generation != job.generation:
                del self._jobs[ticket]
                return deliver(_REFUSED)
            response = json.loads(job.result)
            if not generation[1]:
                return deliver(response)
            publish = getattr(host, "publish_retained", None)
            if not callable(publish):
                return deliver(_REFUSED)
            return publish(job.host_fence, response, deliver)


def _allowed_command(argv):
    if (type(argv) is not list or not argv or len(argv) > 3
            or any(type(part) is not str or len(part) > 4096 for part in argv)):
        return False
    if argv in (["snapshot"], ["screenshot"], ["get", "title"], ["get", "url"]):
        return True
    if len(argv) == 2:
        if argv[0] == "eval":
            return bool(argv[1])
        return argv[0] == "click" and re.fullmatch(r"@e[0-9]{1,20}", argv[1]) is not None
    return len(argv) == 3 and argv[:2] in (
        ["get", "text"], ["get", "html"], ["get", "value"], ["is", "visible"],
    ) and re.fullmatch(r"@e[0-9]{1,20}", argv[2]) is not None
