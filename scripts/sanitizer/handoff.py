"""Operator-only hooks for an authenticated native viewer and trusted host."""
import base64
from html import escape
import json
from time import perf_counter_ns

from fastapi import Depends, HTTPException, Request
from fastapi.responses import HTMLResponse
from sanitizer.agent_browser import _snapshot
from sanitizer.delivery import ON, Refused
from sanitizer.management import _Inspection
from sanitizer_editor.web import mount_editor

from images import _activation


PRIVATE_HEADERS = {
    "Cache-Control": "no-store", "Referrer-Policy": "no-referrer",
    "X-Content-Type-Options": "nosniff",
    "Content-Security-Policy": "default-src 'none'; img-src data:; style-src 'unsafe-inline'; "
                               "frame-ancestors 'none'; base-uri 'none'",
}


def viewer_tools(shell):
    """Extend only the bound human's native viewer. Never wrap the desktop."""
    marker = 'id="settings-panel"'
    if shell.count(marker) != 1:
        raise Refused()
    start = shell.index(">", shell.index(marker)) + 1
    controls = (
        '<nav aria-label="Sanitizer">'
        '<a href="/editor" target="_blank" rel="noopener noreferrer">Open Sanitizer editor</a> '
        '<a href="/sanitizer/compare" target="_blank" rel="noopener noreferrer">Compare protections</a>'
        '</nav>'
    )
    return shell[:start] + controls + shell[start:]


def _timed(variant):
    start = perf_counter_ns()
    value, matches = variant()
    return value, matches, (perf_counter_ns() - start) / 1_000_000


def _inspect_active(broker, lists, app, page, value):
    trace = _Inspection()
    try:
        result = broker.transform(lists, app, page, value, context="browser", trace=trace)
    except Refused:
        result = None
    return result, list(trace.matches.values())


def _inspect_draft(client, revision, app, page, channel, original):
    def inspect(**fields):
        return client("inspect", revision=revision, app=app, context="browser", page=page, **fields)

    if channel != "snapshot":
        fields = {"image": original} if channel == "image" else {"text": original}
        result = inspect(**fields)
        return result.get("sanitized"), result["matches"]

    draft = []
    matches = {}
    for row in original:
        updated = {}
        for field, text in row.items():
            result = inspect(text=text)
            for match in result["matches"]:
                matches[(match["list"], match["rule"])] = match
            if result.get("refused"):
                return None, list(matches.values())
            updated[field] = result["sanitized"]
        draft.append(updated)
    return draft, list(matches.values())


def compare(host, client):
    """Called in the service on the page thread after human authorization."""
    if client.owner != host.identity.user:
        raise Refused()
    broker = host.broker
    start = broker._now()[0]
    revision = client("read", environment="development")["revision"]
    with host.target() as (cdp, key, check):
        with broker.lock:
            version = _activation(broker, client.owner)
            if not version.endswith(":" + ON):
                raise Refused()
            # Only the trusted service can read an active collection. Never
            # send rule contents to the viewer or create a delivery grant.
            active, = broker.db.execute(
                "SELECT body FROM active WHERE user=?", (client.owner,)
            ).fetchone()
        lists = json.loads(active)
        app = host.identity.app
        page = {"url": key[-2], "title": key[-1]}
        check()
        snapshot = _snapshot(cdp)
        check()
        dom = host.page.locator("body").inner_text(timeout=2000)
        check()
        image = cdp.send("Page.captureScreenshot", {"format": "png"})["data"]
        check()
        output = {"page": page}
        for name, original in (("dom", dom), ("snapshot", snapshot), ("image", image)):
            value = base64.b64decode(image, validate=True) if name == "image" else original
            current, active_matches, active_ms = _timed(
                lambda: _inspect_active(broker, lists, app, page, value))
            draft, draft_matches, draft_ms = _timed(
                lambda: _inspect_draft(client, revision, app, page, name, original))
            output[name] = dict(original=original, active=current, draft=draft, matches=draft_matches,
                                activeMatches=active_matches, draftMatches=draft_matches,
                                activeMs=active_ms, draftMs=draft_ms)
        check()
        if client("read", environment="development")["revision"] != revision:
            raise Refused()
        with broker.lock:
            if version != _activation(broker, client.owner):
                raise Refused()
        output["elapsedUpperMs"] = max(0, (broker._now()[1] - start) * 1000)
        return output


def _render(data):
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
             '<h1>Compare protections</h1><a href="/editor">Open Sanitizer editor</a>',
             f'<p>Processing upper bound {float(data["elapsedUpperMs"]):.1f} ms</p>']
    for name, title in (("dom", "DOM"), ("snapshot", "Accessibility snapshot"), ("image", "Screenshot")):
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
                parts.append(f'<p>Processing time {group[label + "Ms"]:.1f} ms</p>')
                parts.append(f'<details><summary>{label.title()} rule matches</summary><pre>' +
                             escape(json.dumps(group[label + "Matches"])) + "</pre></details>")
            parts.append("</section>")
        parts.append("</div>")
    return "".join(parts)


def mount(router, client, principal, capture):
    """Mount on a session-bound human origin with the editor's existing CSRF middleware.

    The principal verifies the current authenticated human and exact desktop.
    The private capture callback schedules compare on the owning page thread.
    """
    def observation(request, identity):
        data = capture()
        return {"context": "browser", "page": data["page"], "image": data["image"]["original"],
                "text": data["dom"]["original"]}

    mount_editor(router, client, principal, application="agent-browser", observation=observation)

    @router.get("/sanitizer/diagnostics")
    def diagnostics(identity=Depends(principal)):
        if not identity or identity != client.owner:
            raise HTTPException(403, "human_owner_required")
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
            raise HTTPException(403, "human_owner_required")
        try:
            return HTMLResponse(_render(capture()), headers=PRIVATE_HEADERS)
        except Exception:
            raise HTTPException(409, "Comparison unavailable") from None
