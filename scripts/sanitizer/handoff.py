"""Operator-only hooks for an authenticated native viewer and trusted host."""
from contextvars import ContextVar
from dataclasses import dataclass
from hashlib import sha256
from html import escape
import json
import re

from fastapi import Depends, HTTPException, Request
from fastapi.responses import HTMLResponse, RedirectResponse
from sanitizer.agent_browser import _snapshot
from sanitizer.delivery import OFF, ON, Refused
from sanitizer.management import Management
from sanitizer_editor.web import mount_editor
from starlette.concurrency import run_in_threadpool

from images import _activation
from protected import profile_scope


PRIVATE_HEADERS = {
    "Cache-Control": "no-store", "Referrer-Policy": "no-referrer",
    "X-Content-Type-Options": "nosniff",
    "Content-Security-Policy": "default-src 'none'; img-src data:; style-src 'unsafe-inline'; "
                               "frame-ancestors 'none'; base-uri 'none'",
}


VIEWER_PREFIX = "/sanitizer/viewer"
VIEWER_ID = re.compile(r"[A-Za-z0-9_-]{1,128}")


@dataclass(frozen=True)
class ViewerSelection:
    """Native owner's live selection, independent of agent protection or delivery."""

    owner: str
    browser: str
    application: str
    session: str
    profile: str
    page_key: tuple[str, str, str, str, str]
    generation: str

    def context_id(self, viewer_id):
        fields = (viewer_id, self.owner, self.browser, self.application, self.session,
                  self.profile, self.page_key, self.generation)
        return sha256(json.dumps(fields).encode()).hexdigest()


def viewer_tools(shell, viewer_id=None):
    """Add a shield to the existing authenticated Native viewer's actions."""
    settings = '<button id="settings"'
    panel = 'id="settings-panel"'
    if (not isinstance(viewer_id, str) or not VIEWER_ID.fullmatch(viewer_id)
            or shell.count(settings) != 1 or shell.count(panel) != 1):
        return shell
    root = f"{VIEWER_PREFIX}/{viewer_id}"
    shield = (
        f'<a id="sanitizer-shield" class="icon-button" href="{root}/editor"'
        ' aria-label="Sanitizer" title="Sanitizer" target="_blank" rel="noopener noreferrer">'
        '<svg aria-hidden="true" viewBox="0 0 24 24">'
        '<path d="M12 22s7-3 7-10V5l-7-3-7 3v7c0 7 7 10 7 10z"/></svg></a>'
    )
    controls = (
        '<nav aria-label="Sanitizer previews">'
        f'<a href="{root}/compare" target="_blank" rel="noopener noreferrer">Compare protections</a>'
        '</nav>'
    )
    start = shell.index(">", shell.index(panel)) + 1
    return (shell[:start] + controls + shell[start:]).replace(settings, shield + settings, 1)


def _mount_viewer(router, client, principal, selection, capture):
    """Resolve the Native viewer lease through its owner on every editor request."""
    viewer = VIEWER_PREFIX + "/{viewer_id}"
    context = viewer + "/{context_id}"

    def current(request, identity):
        viewer_id = request.path_params["viewer_id"]
        error = HTTPException(403, "viewer_selection_unavailable", headers=PRIVATE_HEADERS)
        if (not identity or identity != client.owner or not VIEWER_ID.fullmatch(viewer_id)
                or request.headers.get("sec-fetch-site") != "same-origin"):
            raise error
        try:
            bound = selection(request, viewer_id)
        except Exception:
            raise error from None
        if (type(bound) is not ViewerSelection or bound.owner != identity
                or bound.application != "agent-browser"
                or not all(type(field) is str and field for field in (
                    bound.browser, bound.session, bound.profile, bound.generation,
                ))
                or type(bound.page_key) is not tuple or len(bound.page_key) != 5
                or not all(type(field) is str and field for field in bound.page_key[:-1])
                or type(bound.page_key[-1]) is not str):
            raise error
        expected = request.path_params.get("context_id")
        if expected is not None and expected != bound.context_id(viewer_id):
            raise error
        return bound

    def location(request, bound, page):
        viewer_id = request.path_params["viewer_id"]
        return f"{VIEWER_PREFIX}/{viewer_id}/{bound.context_id(viewer_id)}/{page}"

    @router.get(viewer + "/editor")
    def open_editor(request: Request, identity=Depends(principal)):
        bound = current(request, identity)
        return RedirectResponse(location(request, bound, "editor") + "?presentation=panel",
                                303, headers=PRIVATE_HEADERS)

    @router.get(viewer + "/compare")
    def open_compare(request: Request, identity=Depends(principal)):
        bound = current(request, identity)
        return RedirectResponse(location(request, bound, "compare"), 303, headers=PRIVATE_HEADERS)

    mount_context_editor(router, client, principal, context + "/editor", current)

    @router.get(context + "/compare")
    def comparison(request: Request, identity=Depends(principal)):
        bound = current(request, identity)
        try:
            result = capture(bound)
        except Exception:
            raise HTTPException(409, "Comparison unavailable", headers=PRIVATE_HEADERS) from None
        if current(request, identity) != bound:
            raise HTTPException(403, "viewer_selection_unavailable", headers=PRIVATE_HEADERS)
        return HTMLResponse(_render(result, location(request, bound, "editor") + "?presentation=panel"),
                            headers=PRIVATE_HEADERS)


def mount_context_editor(router, client, principal, prefix, current):
    """Mount the shared editor for a live owner-supplied selection."""
    editor_request = ContextVar("sanitizer_editor_request")
    mutations = {"configure", "assign-scope", "rollback-linked", "save", "activate", "rollback"}

    async def contextual_owner(request: Request, identity=Depends(principal)):
        await run_in_threadpool(current, request, identity)
        token = editor_request.set((request, identity))
        try:
            yield identity
        finally:
            editor_request.reset(token)

    def contextual_client(operation, **args):
        # The editor parses the request before dispatch. Revalidate the lease
        # immediately before effects and again before returning private reads.
        request, identity = editor_request.get()
        bound = current(request, identity)
        if operation == "scope-status":
            args["page"] = {"url": bound.page_key[-2], "title": bound.page_key[-1]}
        result = client(operation, **args)
        if operation not in mutations:
            current(request, identity)
        return result

    contextual_client.owner = client.owner
    contextual_client.environment = getattr(client, "environment", "development")

    def metadata(request, identity):
        bound = current(request, identity)
        return {"context": "browser", **profile_scope(bound.profile),
                "page": {"url": bound.page_key[-2], "title": bound.page_key[-1]}}

    mount_editor(router, contextual_client, contextual_owner, prefix=prefix,
                 application="agent-browser", observation=metadata)


def _compare_snapshot(compare_text, rows):
    variants = {
        name: {"sanitized": [], "matches": {}, "elapsed_ms": 0, "refused": False}
        for name in ("active", "draft")
    }
    for row in rows:
        for variant in variants.values():
            variant["sanitized"].append({})
        for field, value in row.items():
            for name, result in compare_text(text=value).items():
                variant = variants[name]
                variant["elapsed_ms"] += result["elapsed_ms"]
                variant["refused"] |= result.get("refused", False)
                variant["matches"].update({
                    (match["list"], match["rule"]): match for match in result["matches"]
                })
                if not variant["refused"]:
                    variant["sanitized"][-1][field] = result["sanitized"]
    for variant in variants.values():
        variant["matches"] = list(variant["matches"].values())
        if variant["refused"]:
            del variant["sanitized"]
    return variants


def compare(session, client, selection=None):
    """Compare one snapshot per channel for the admitted browser profile and page."""
    host = session.host
    if host is None or client.owner != host.identity.user:
        raise Refused()
    if selection is not None and (
            selection.owner != host.identity.user or selection.application != host.identity.app
            or selection.session != host.identity.session or selection.profile != session.profile):
        raise Refused()
    broker = host.broker
    start = broker._now()[0]
    environment = getattr(client, "environment", "development")
    revision = client("read", environment=environment)["revision"]
    with host.target() as (cdp, key, check):
        if selection is not None and selection.page_key != key:
            raise Refused()
        version = _activation(broker, client.owner)
        if version.rsplit(":", 1)[-1] not in (ON, OFF):
            raise Refused()
        page = {"url": key[-2], "title": key[-1]}
        full_compare = hasattr(Management, "_compare")
        if full_compare:
            snapshot = _snapshot(cdp)
            check()
            dom = host.page.locator("body").inner_text(timeout=2000)
            check()
        image = cdp.send("Page.captureScreenshot", {
            "format": "png", "captureBeyondViewport": False, "fromSurface": True,
        })["data"]
        check()

        def compare_capture(**fields):
            return client("compare", revision=revision, environment=environment,
                          app=host.identity.app, context="browser", page=page,
                          **profile_scope(session.profile), **fields)

        output = {}
        if full_compare:
            comparisons = [
                ("dom", dom, compare_capture(text=dom)),
                ("snapshot", snapshot, _compare_snapshot(compare_capture, snapshot)),
                ("image", image, compare_capture(image=image)),
            ]
        else:
            # The original service compares a single authorized screenshot.
            variants = client("compare-current", revision=revision, environment=environment,
                              app=host.identity.app, page=page, image=image)
            comparisons = [("image", image, variants)]
        for name, original, variants in comparisons:
            active, draft = variants["active"], variants["draft"]
            output[name] = dict(original=original, active=active.get("sanitized"),
                                draft=draft.get("sanitized"), activeMatches=active["matches"],
                                draftMatches=draft["matches"], activeMs=active.get("elapsed_ms"),
                                draftMs=draft.get("elapsed_ms"))
        if (client("read", environment=environment)["revision"] != revision
                or session.host is not host):
            raise Refused()
        check()
        if version != _activation(broker, client.owner):
            raise Refused()
        output["elapsedUpperMs"] = max(0, (broker._now()[1] - start) * 1000)
        return output


def _render(data, editor_url="/editor"):
    parts = ['<!doctype html><html lang="en"><meta charset="utf-8">'
             '<meta name="viewport" content="width=device-width, initial-scale=1">'
             '<title>Compare protections</title><style>'
             'body {font: 1rem system-ui; margin: 1.25rem;}'
             '.comparison {display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 1rem;}'
             '.comparison section {border: 1px solid; padding: .75rem;}'
             'pre {white-space: pre-wrap; overflow-wrap: anywhere;}'
             'img {max-width: 100%; height: auto;}'
             '@media (max-width: 48rem) {.comparison {grid-template-columns: 1fr;}}'
             '</style>',
             f'<h1>Compare protections</h1><a href="{escape(editor_url)}">Open Sanitizer editor</a>',
             f'<p>Processing upper bound {float(data["elapsedUpperMs"]):.1f} ms</p>']
    for name, title in (("dom", "DOM"), ("snapshot", "Accessibility snapshot"), ("image", "Screenshot")):
        if name not in data:
            continue
        group = data[name]
        parts.append(f'<h2>{title}</h2><div class="comparison">')
        for label in ("original", "active", "draft"):
            value = group[label]
            parts.append(f'<section><h3>{label.title()}</h3>')
            if value is None:
                parts.append("<p>Withheld</p>")
            elif name == "image":
                mime, encoded = ("png", value) if label == "original" else ("jpeg", value["jpeg"])
                parts.append(f'<img alt="{label.title()} screenshot" src="data:image/{mime};base64,{escape(encoded)}">')
            else:
                parts.append("<pre>" + escape(json.dumps(value, ensure_ascii=False, indent=2)) + "</pre>")
            if label != "original":
                if group[label + "Ms"] is not None:
                    parts.append(f'<p>Processing time {group[label + "Ms"]:.1f} ms</p>')
                parts.append(f'<details><summary>{label.title()} rule matches</summary><pre>' +
                             escape(json.dumps(group[label + "Matches"])) + "</pre></details>")
            parts.append("</section>")
        parts.append("</div>")
    return "".join(parts)


def mount(router, client, principal, capture, *, viewer_selection=None, viewer_capture=None):
    """Mount on a session-bound human origin with the editor's existing CSRF middleware.

    The principal verifies the current authenticated human and exact desktop.
    The private capture callback schedules compare on the owning page thread.
    The optional Native hooks read only the current owner-authenticated viewer
    lease and run compare(session, client, selection) for its exact session.
    """
    if (viewer_selection is None) != (viewer_capture is None):
        raise ValueError("both Native viewer callbacks are required")
    if viewer_selection is not None:
        _mount_viewer(router, client, principal, viewer_selection, viewer_capture)
    mount_editor(router, client, principal, application="agent-browser")

    @router.get("/sanitizer/diagnostics")
    def diagnostics(identity=Depends(principal)):
        if not identity or identity != client.owner:
            raise HTTPException(403, "human_owner_required", headers=PRIVATE_HEADERS)
        return HTMLResponse(
            '<!doctype html><meta charset="utf-8"><title>Sanitizer private previews</title>'
            '<h1>Sanitizer private previews</h1>'
            '<a href="/sanitizer/compare">Compare selected tab</a>',
            headers=PRIVATE_HEADERS,
        )

    @router.get("/sanitizer/compare")
    def comparison(request: Request, identity=Depends(principal)):
        if (not identity or identity != client.owner
                or request.headers.get("sec-fetch-site") != "same-origin"):
            raise HTTPException(403, "human_owner_required", headers=PRIVATE_HEADERS)
        try:
            return HTMLResponse(_render(capture()), headers=PRIVATE_HEADERS)
        except Exception:
            raise HTTPException(409, "Comparison unavailable", headers=PRIVATE_HEADERS) from None
