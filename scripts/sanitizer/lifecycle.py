"""Agent Browser's ordinary clients over one trusted disposable task admission."""

from dataclasses import dataclass
import json
import os
from pathlib import Path
import re
import stat
from typing import Callable
from urllib.parse import urlsplit

from gateway import Session, _allowed, serve as serve_commands
from retained import WITHHELD, record_id
from settings import identifier
from trusted_host import HostedTask

_REFUSED = {"refused": True}
_ROUTE = "ab-san"
_SOCKET = "task.sock"
_DISPOSABLE = "disposable:"
_EVALUATION_LIMIT = 4096

_PAGE_TOOLS = {
    "browser_snapshot": ("snapshot",),
    "browser_screenshot": ("screenshot",),
    "browser_get_title": ("get", "title"),
    "browser_get_url": ("get", "url"),
    "sanitizer_status": ("sanitizer", "status"),
}
_SELECTOR_TOOLS = {
    "browser_get_text": ("get", "text"),
    "browser_get_html": ("get", "html"),
    "browser_get_value": ("get", "value"),
    "browser_is_visible": ("is", "visible"),
    "browser_click": ("click",),
}


def _reference(value):
    return type(value) is str and re.fullmatch(r"@e[0-9]{1,20}", value) is not None


@dataclass(frozen=True)
class Admission:
    """An authenticated front end selects the task and profile before launch."""

    task_key: str
    service: str
    agent: str
    name: str
    url: str
    profile: str
    request_id: str | None = None

    def __post_init__(self):
        if (not all(identifier(value) for value in (self.task_key, self.service, self.agent, self.profile))
                or not self.profile.startswith(_DISPOSABLE)
                or self.profile == _DISPOSABLE or len(self.profile) > 128
                or not isinstance(self.name, str) or not self.name.strip() or len(self.name) > 160
                or any(ord(char) < 32 for char in self.name)
                or (self.request_id is not None and not identifier(self.request_id))
                or not isinstance(self.url, str) or not self.url or len(self.url) > 8192
                or any(ord(char) <= 32 for char in self.url)):
            raise ValueError("invalid disposable task admission")
        url = urlsplit(self.url)
        if url.scheme not in ("http", "https") or not url.hostname or url.username is not None:
            raise ValueError("invalid enrolled page")

    def matches_open(self, arguments):
        expected = {
            "taskKey": self.task_key,
            "serviceName": self.service,
            "agentName": self.agent,
            "taskName": self.name,
            "url": self.url,
            "profileMode": "disposable",
        }
        return (arguments.keys() <= expected.keys() | {"mode", "requestId"}
                and all(arguments.get(key) == value for key, value in expected.items())
                and arguments.get("mode", "automation") == "automation"
                and arguments.get("requestId", self.request_id or self.task_key)
                == (self.request_id or self.task_key))


@dataclass(frozen=True)
class TaskIdentity:
    """Browser owner evidence, including the exact physical target."""

    task_id: str
    profile_id: str
    browser_id: str
    tab_id: str
    target_id: str
    process_pid: int

    def __post_init__(self):
        if (not all(identifier(value) for value in (
                self.task_id, self.profile_id, self.browser_id, self.tab_id, self.target_id,
        )) or type(self.process_pid) is not int or self.process_pid <= 0):
            raise ValueError("invalid browser owner identity")

    def fields(self):
        return {
            "taskId": self.task_id, "profileId": self.profile_id, "browserId": self.browser_id,
            "tabId": self.tab_id, "targetId": self.target_id,
        }


@dataclass(frozen=True)
class BrowserTask:
    """Owner-supplied adapters for its exact Session, browser and target.

    verify must return fresh owner evidence or refuse. close returns True only
    after verifying the original disposable task was released. Both callbacks
    run on the owner browser thread. An optional HostedTask already owns
    the same Session claim and can use this lifecycle's enrolled route.
    """

    identity: TaskIdentity
    session: Session
    verify: Callable[[], TaskIdentity]
    close: Callable[[], bool]
    authority: HostedTask | None = None

    def __post_init__(self):
        if (not isinstance(self.identity, TaskIdentity) or not isinstance(self.session, Session)
                or not callable(self.verify) or not callable(self.close)
                or (self.authority is not None and not isinstance(self.authority, HostedTask))):
            raise ValueError("invalid browser owner binding")


class Lifecycle:
    """Retain one admitted task for this private seat, without retrying launch or close."""

    def __init__(self, admission, *, launch, isolated, spawn_agent=None, diagnostics=None):
        if (not isinstance(admission, Admission) or not callable(launch) or not callable(isolated)
                or (spawn_agent is not None and not callable(spawn_agent))):
            raise ValueError("trusted lifecycle admission required")
        self.admission = admission
        self._launch = launch
        self._isolated = isolated
        self._spawn_agent = spawn_agent
        self._diagnostics = diagnostics
        self._launch_attempted = False
        self._close_attempted = False
        self._closed = False
        self._task = None

    def _command(self, request, deliver):
        if (type(request) is not list or len(request) < 3 or request[0] != "lifecycle"
                or any(type(value) is not str or not value for value in request)
                or not _allowed(self._isolated)):
            return deliver(_REFUSED)
        if request[1] == "cli":
            return self._cli(request[2:], deliver)
        if request[1] == "mcp" and len(request) == 4:
            try:
                arguments = json.loads(request[3])
            except (ValueError, RecursionError):
                return deliver(_REFUSED)
            if type(arguments) is dict:
                return self._mcp(request[2], arguments, deliver)
        return deliver(_REFUSED)

    def _cli(self, argv, deliver):
        if argv == ["sanitizer", "status"] and not self._launch_attempted and self._diagnostics:
            status = self._diagnostics.status(integration_enabled=False)
            return deliver({"result": {"installation": status["installation"],
                                       "effectivePolicy": "unresolved", "guidance": status["guidance"]}})
        match argv:
            case ["open", url] if url == self.admission.url:
                return self._open(deliver)
            case ["continue", task_id]:
                return self._observe(task_id, deliver)
            case ["close", *task] if len(task) <= 1:
                task_id = task[0] if task else self._implicit_task()
                return self._close(task_id, deliver)
            case ["retained", "read", retained] if record_id(retained):
                return self._retained_read(self._implicit_task(), retained, deliver)
            case ["sanitizer", *_, "--delegation-id", _grant]:
                return self._delegated(argv, deliver)
            case ["eval", _]:
                return self._page(self._implicit_task(), argv, deliver)
        if (tuple(argv) in _PAGE_TOOLS.values()
                or (tuple(argv[:-1]) in _SELECTOR_TOOLS.values() and _reference(argv[-1]))):
            return self._page(self._implicit_task(), argv, deliver)
        return deliver(_REFUSED)

    def _mcp(self, name, arguments, deliver):
        if name == "browser_open" and self.admission.matches_open(arguments):
            return self._open(deliver)
        task_id = arguments.get("taskId")
        if name == "browser_command" and arguments.keys() == {"taskId", "action", "params"}:
            params = arguments["params"]
            if arguments["action"] == "evaluate" and type(params) is dict and params.keys() == {"script"}:
                script = params["script"]
                if type(script) is str and 0 < len(script) <= _EVALUATION_LIMIT:
                    return self._page(task_id, ["eval", script], deliver)
        if name == "browser_close" and arguments.keys() <= {"taskId", "scope"}:
            if arguments.get("scope", "task") == "task":
                return self._close(task_id, deliver)
        if (name == "browser_read_retained" and arguments.keys() == {"taskId", "recordId"}
                and record_id(arguments["recordId"])):
            return self._retained_read(task_id, arguments["recordId"], deliver)
        if arguments.keys() == {"taskId"}:
            if name == "browser_continue":
                return self._observe(task_id, deliver)
            if name in _PAGE_TOOLS:
                return self._page(task_id, list(_PAGE_TOOLS[name]), deliver)
        if (name in _SELECTOR_TOOLS and arguments.keys() == {"taskId", "selector"}
                and _reference(arguments["selector"])):
            return self._page(task_id, [*_SELECTOR_TOOLS[name], arguments["selector"]], deliver)
        return deliver(_REFUSED)

    def _implicit_task(self):
        return self._task.identity.task_id if self._task is not None else None

    def _open(self, deliver):
        if not self._launch_attempted:
            # Losing the reply cannot make a later Open start a second browser.
            self._launch_attempted = True
            try:
                task = self._launch(self.admission)
                if (not isinstance(task, BrowserTask) or task.identity.profile_id != self.admission.profile
                        or task.session.profile != self.admission.profile or task.verify() != task.identity):
                    return deliver(_REFUSED)
                if task.authority is None:
                    task.session.claim_hosted_admission()
                else:
                    task.authority.bind_lifecycle(
                        task.session, agent=self.admission.agent, task=self.admission.task_key,
                        session_id=task.identity.task_id, spawn=self._spawn_agent,
                    )
            except Exception:
                return deliver(_REFUSED)
            self._task = task
        return self._observe(self._implicit_task(), deliver, opening=True)

    def _verified(self, task_id):
        if self._task is None or not isinstance(task_id, str) or task_id != self._implicit_task():
            return False
        try:
            return (_allowed(self._isolated) and self._task.session.has_supervisor_isolation()
                    and self._task.verify() == self._task.identity)
        except Exception:
            return False

    def _observe(self, task_id, deliver, *, opening=False):
        def project(response):
            metadata = response.get("result")
            if opening:
                if (type(metadata) is not dict or metadata.keys() != {"url", "title"}
                        or any(type(value) is not str for value in metadata.values())):
                    return deliver(_REFUSED)
            elif isinstance(metadata, str):
                metadata = {"url": metadata}
            else:
                return deliver(_REFUSED)
            binding = self._task.identity
            return deliver({"result": {
                **binding.fields(), **metadata, "mode": "automation", "status": "observed",
                "urlObserved": True, "transientPageState": "existing_target_observed_not_reconstructed",
                "briefing": {"processPid": binding.process_pid},
            }})

        return self._page(task_id, ["get", "page" if opening else "url"], project)

    def _retained_read(self, task_id, record, deliver):
        def settle(response):
            return deliver(response if "result" in response else {"refused": WITHHELD})

        return self._page(task_id, ["retained", "read", record], settle)

    def _page(self, task_id, argv, deliver):
        if self._close_attempted or self._task is None or task_id != self._implicit_task():
            return deliver(_REFUSED)
        # Recheck exact owner evidence before dispatch and publication under
        # the Session's existing policy and document fences.
        return self._task.session._command(argv, deliver, identity_check=lambda: self._verified(task_id))

    def _delegated(self, argv, deliver):
        task_id = self._implicit_task()
        if (self._close_attempted or not self._verified(task_id) or self._task.authority is None):
            return deliver(_REFUSED)

        def publish(response):
            return deliver(response if self._verified(task_id) else _REFUSED)

        return self._task.authority.redeem_lifecycle(argv, publish)

    def _close(self, task_id, deliver, *, outcome="completed"):
        if not isinstance(task_id, str) or task_id != self._implicit_task():
            return deliver(_REFUSED)
        if not self._close_attempted:
            if not self._verified(task_id):
                return deliver(_REFUSED)
            self._close_attempted = True
            try:
                if self._task.authority is None:
                    self._task.session.close()
                else:
                    self._task.authority.close(outcome)
            except Exception:
                _allowed(self._task.close)
                return deliver(_REFUSED)
            self._closed = _allowed(self._task.close)
        if not self._closed:
            return deliver(_REFUSED)
        return deliver({"result": {
            "closed": True, "taskId": task_id, "sessionId": task_id,
            "browserId": self._task.identity.browser_id,
            "disposition": "browser_closed", "taskRetained": False,
        }})


def serve(runtime_directory, lifecycle, stop, *, ready=None, on_tick=None):
    """Serve a fresh isolated seat on the owner browser thread."""
    runtime = Path(runtime_directory)
    info = runtime.lstat()
    if (not runtime.is_absolute() or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid() or info.st_mode & 0o077
            or not _allowed(lifecycle._isolated)):
        raise ValueError("private isolated task runtime required")
    route = runtime / _ROUTE
    # Keep enrollment visible after transport loss. Explicitly provide a fresh
    # isolated runtime for another logical task or a replacement owner.
    route.mkdir(mode=0o700)
    path = route / _SOCKET
    try:
        serve_commands(path, lifecycle, stop, ready=ready, on_ready=lambda: path.chmod(0o600),
                       on_tick=on_tick)
    finally:
        if lifecycle._task is not None:
            try:
                lifecycle._close(lifecycle._implicit_task(), lambda _: None, outcome="cancelled")
            finally:
                task = lifecycle._task
                if task.authority is not None:
                    task.authority.close("cancelled")
                task.session.close()
