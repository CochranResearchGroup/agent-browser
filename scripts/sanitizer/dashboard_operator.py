"""Bind the authenticated dashboard shield to its owner's selected browser tab."""

from dataclasses import dataclass
import re
from urllib.parse import urlsplit

from fastapi import Depends, HTTPException, Request
from fastapi.responses import HTMLResponse

from dependency import OwnerUnavailable
from handoff import PRIVATE_HEADERS, _render, compare, mount_context_editor


PREFIX = "/sanitizer/dashboard"
_CONTEXT = re.compile(r"[0-9a-f]{64}")


@dataclass(frozen=True)
class DashboardTarget:
    """The workspace owner's current tab and selection generation."""

    browser_id: str
    tab_id: str
    session_id: str
    target_id: str
    profile_id: str
    epoch: str

    def project(self):
        return {"browserId": self.browser_id, "tabId": self.tab_id, "sessionId": self.session_id,
                "targetId": self.target_id, "profileId": self.profile_id}


class DashboardOperator:
    """Serve the existing private operator socket from an authenticated host.

    Dispatch runs the operation on the workspace's selected supervisor.
    The selection callback runs on that browser thread. It must read the
    current owner-controlled selection, with a new epoch on reconnect or
    replacement. Neither callback receives requested IDs or page content.
    """

    def __init__(self, owner, dispatch, selected, *, editor_origin, settings=None, setup=None):
        url = urlsplit(editor_origin)
        if (url.scheme != "https" or not url.hostname or url.username is not None
                or url.password is not None or editor_origin != f"https://{url.netloc}"):
            raise ValueError("a canonical HTTPS editor origin is required")
        if settings is not None and settings.owner != owner:
            raise ValueError("settings owner mismatch")
        if setup is not None and setup.binding["owner"] != owner:
            raise ValueError("setup owner mismatch")
        if not callable(dispatch) or not callable(selected):
            raise ValueError("workspace owner dispatch and selection are required")
        self.owner = owner
        self.dispatch = dispatch
        self.selected = selected
        self.editor_origin = editor_origin
        self.settings = settings
        self.setup = setup

    def _current(self, supervisor):
        target = self.selected()
        if (type(target) is not DashboardTarget
                or not all(type(x) is str and x for x in (*target.project().values(), target.epoch))):
            raise OwnerUnavailable
        status, _ = supervisor.operator_session()
        bound = supervisor.selection(target.epoch)
        if (status.binding != {"owner": self.owner, "browserId": target.browser_id, "tabId": target.tab_id}
                or bound.owner != self.owner or bound.application != "agent-browser"
                or (bound.browser, bound.session, bound.profile, bound.page_key[0], bound.generation)
                != (target.browser_id, target.session_id, target.profile_id, target.target_id, target.epoch)
                or self.selected() != target):
            raise OwnerUnavailable
        return target, bound, status

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
        if type(request) is not dict or request.get("owner") != self.owner:
            return {"refused": True}
        if request.get("action") == "settings" and self.settings is not None:
            return self.settings.command(request)
        if self.setup is not None and request == self.setup.binding:
            return self.setup.command(request)
        if set(request) != {"owner", "browserId", "tabId"}:
            return {"refused": True}

        def read(supervisor):
            target, bound, status = self._current(supervisor)
            result = status.command(request).get("result")
            if result is None or self._current(supervisor)[:2] != (target, bound):
                raise OwnerUnavailable
            context = bound.context_id(target.tab_id)
            root = f"{self.editor_origin}{PREFIX}/{context}"
            result.pop("previewUrl", None)
            result["selection"] = target.project()
            result["editorUrl"] = root + "/editor" if result["connected"] or not result["enabled"] else None
            if result["connected"]:
                result["previewUrl"] = root + "/diagnostics"
            return {"result": result}

        try:
            return self.dispatch(read)
        except Exception:
            return {"refused": True}

    def mount(self, router, client, principal):
        """Use the editor origin's existing authenticated human and CSRF controls."""
        if client.owner != self.owner:
            raise ValueError("editor owner mismatch")

        def resolve(supervisor, context):
            target, bound, status = self._current(supervisor)
            if context != bound.context_id(target.tab_id):
                raise OwnerUnavailable
            return bound, status.session

        def context_for(request, identity):
            context = request.path_params["context_id"]
            if identity != self.owner or not _CONTEXT.fullmatch(context):
                raise denied()
            return context

        def denied():
            return HTTPException(403, "dashboard_selection_unavailable", headers=PRIVATE_HEADERS)

        def current(request, identity):
            context = context_for(request, identity)
            try:
                return self.dispatch(lambda owner: resolve(owner, context))[0]
            except Exception:
                raise denied() from None

        def capture(supervisor, context):
            bound, session = resolve(supervisor, context)
            result = compare(session, client, bound)
            resolve(supervisor, context)
            return result

        route = PREFIX + "/{context_id}"
        mount_context_editor(router, client, principal, route + "/editor", current)

        @router.get(route + "/diagnostics")
        def diagnostics(request: Request, identity=Depends(principal)):
            current(request, identity)
            context = request.path_params["context_id"]
            return HTMLResponse(
                '<!doctype html><meta charset="utf-8"><title>Sanitizer private previews</title>'
                '<h1>Sanitizer private previews</h1>'
                f'<a href="{PREFIX}/{context}/compare">Compare selected tab</a>',
                headers=PRIVATE_HEADERS,
            )

        @router.get(route + "/compare")
        def comparison(request: Request, identity=Depends(principal)):
            context = context_for(request, identity)
            if request.headers.get("sec-fetch-site") != "same-origin":
                raise denied()
            bound = current(request, identity)
            error = HTTPException(409, "Comparison unavailable", headers=PRIVATE_HEADERS)
            try:
                result = self.dispatch(lambda owner: capture(owner, context))
            except Exception:
                raise error from None
            if current(request, identity) != bound:
                raise denied()
            return HTMLResponse(_render(result, f"{PREFIX}/{context}/editor"), headers=PRIVATE_HEADERS)
