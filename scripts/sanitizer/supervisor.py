"""Owner-side enrollment for a single installed Agent Browser seat."""

from concurrent.futures import Future
from contextlib import ExitStack
from queue import Empty, Queue
from typing import Callable
from dataclasses import dataclass
from pathlib import Path

from sanitizer.delivery import Identity
from codex_host import CodexStatusFrontend
from delegation import Binding
from dependency import OwnerUnavailable
from gateway import Runtime, Session
from host_setup import _load_inventory, host_setup_diagnostics
from setup import ProductionDiagnostics
from lifecycle import BrowserTask, Lifecycle, TaskIdentity, serve
from operator_status import OperatorStatus
from protected import BrowserHost
from trusted_host import HostedTask


@dataclass(frozen=True)
class BrowserLease:
    """Issued by the browser owner on its automation thread."""
    identity: TaskIdentity
    page: object
    ordinary: Callable
    authorize: Callable
    verify: Callable
    close: Callable


class Supervisor:
    """Mount once in the authenticated deployment owner's process.

    Use Sanitizer management directly inside the service, or provide the
    existing inventory-bound broker. No seat request selects these inputs.
    """

    def __init__(self, admission, *, operator, endpoint, management=None,
                 inventory=None, generation=None, broker=None,
                 settings, journal, binary, deadline, codex, cwd, env, launch_isolated,
                 launch_browser, isolated, spawn_agent, editor_url=None, preview_url=None):
        owner = operator.operator
        if owner != settings.owner:
            raise OwnerUnavailable
        self._lease = None
        self._status = self._frontend = None
        if management is not None:
            if any(value is not None for value in (inventory, generation, broker)):
                raise OwnerUnavailable
            diagnostics = ProductionDiagnostics(owner, management)
            broker = diagnostics.broker
        else:
            if inventory is None or type(generation) is not int or broker is None:
                raise OwnerUnavailable
            inventory = Path(inventory)
            diagnostics = host_setup_diagnostics(owner, inventory_path=inventory)
        runtime = Runtime(isolated=isolated, settings=settings.store)
        self._cleanup = ExitStack()
        self._pending = Queue(maxsize=8)

        def launch(request):
            if management is not None:
                current = diagnostics.current
            else:
                approved = _load_inventory(inventory, owner)
                if (approved.generation != generation or approved.asba_application == "agent-browser"
                        or not any(c.name == "agent-browser" for c in approved.consumers)):
                    raise OwnerUnavailable

                def current():
                    return _load_inventory(inventory, owner) == approved

            if diagnostics.status(integration_enabled=False)["installation"] != "compatible" or not current():
                raise OwnerUnavailable
            lease = launch_browser(request)
            attempted = False

            def close():
                nonlocal attempted
                if attempted:
                    return False
                attempted = True
                self._lease = None
                return lease.close()

            self._cleanup.callback(close)
            binding = lease.identity

            def verify():
                if isolated() is True and current():
                    return lease.verify()
                return None

            if binding.profile_id != request.profile or verify() != binding:
                raise OwnerUnavailable
            host = BrowserHost(broker, Identity("host", owner, "agent-browser", binding.task_id),
                               lease.page, endpoint, lease.authorize)
            self._browser_host = host
            session = Session(request.profile, lease.ordinary, runtime=runtime, host=host)
            self._cleanup.callback(session.close)
            authority = HostedTask(
                journal, Binding(owner, request.agent, request.task_key, binding.task_id, request.profile),
                session, binary=binary, task_deadline=deadline, settings=settings,
            )
            self._cleanup.callback(authority.close, "cancelled")
            self._frontend = CodexStatusFrontend(
                authority, operator, codex=codex, cwd=cwd, env=env, launch_isolated=launch_isolated,
            )
            self._status = OperatorStatus(owner, binding.browser_id, binding.tab_id, session,
                                          settings=settings, editor_url=editor_url, preview_url=preview_url)

            self._lease = BrowserTask(binding, session, verify, close, authority=authority)
            return self._lease

        self.lifecycle = Lifecycle(admission, launch=launch, isolated=isolated,
                                   spawn_agent=spawn_agent, diagnostics=diagnostics)

    def frontend(self):
        """Operator turns independently authenticate their Unix peer."""
        if self._lease is None or self.lifecycle._task is not self._lease:
            raise OwnerUnavailable
        return self._frontend

    def operator_session(self):
        """Call on the owner thread after authenticating the operator and current tab."""
        task = self._lease
        if task is None or task.verify() != task.identity or self.lifecycle._task is not task:
            raise OwnerUnavailable
        return self._status, self._frontend

    def selection(self, generation):
        """The viewer owner supplies its live selection epoch after verifying its lease."""
        from handoff import ViewerSelection
        status, _ = self.operator_session()
        host = self._browser_host
        from sanitizer.agent_browser import _identity
        cdp = host.page.context.new_cdp_session(host.page)
        try:
            key = _identity(cdp)
            if (key[0] != self._lease.identity.target_id or host.authorize(*key[-2:]) is not True
                    or key != _identity(cdp)):
                raise OwnerUnavailable
            return ViewerSelection(host.identity.user, self._lease.identity.browser_id,
                                   host.identity.app, host.identity.session,
                                   status.session.profile, key, generation)
        finally:
            cdp.detach()

    def dispatch(self, operation):
        """Run a trusted operator adapter on the Playwright thread from another thread."""
        future = Future()
        self._pending.put_nowait((operation, future))
        try:
            return future.result(timeout=10)
        finally:
            future.cancel()

    def _tick(self):
        try:
            operation, future = self._pending.get_nowait()
        except Empty:
            return
        if future.set_running_or_notify_cancel():
            try:
                future.set_result(operation(self))
            except Exception as exc:
                future.set_exception(exc)

    def serve(self, seat, stop, *, ready=None):
        with self._cleanup:
            serve(seat, self.lifecycle, stop, ready=ready, on_tick=self._tick)
