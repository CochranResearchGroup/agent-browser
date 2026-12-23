"""Operator-only hooks for an authenticated native viewer and trusted host."""
import base64
from html import escape
import json

from fastapi import Depends, HTTPException, Request
from fastapi.responses import HTMLResponse
from sanitizer.agent_browser import _snapshot
from sanitizer.delivery import ON, Refused
from sanitizer_editor.web import mount_editor

from images import _activation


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
            current = broker.transform(json.loads(active), host.identity.app, page, value,
                                       context="browser")
            def inspect(text=None):
                fields = {"image": original} if name == "image" else {"text": text}
                return client("inspect", revision=revision, app=host.identity.app,
                              context="browser", page=page, **fields)

            matches = []
            if name == "snapshot":
                draft = []
                for row in original:
                    updated = {}
                    for field, text in row.items():
                        result = inspect(text)
                        updated[field] = result["sanitized"]
                        matches.extend(result["matches"])
                    draft.append(updated)
            else:
                result = inspect(original)
                draft, matches = result["sanitized"], result["matches"]
            output[name] = dict(original=original, active=current, draft=draft, matches=matches)
        check()
        if client("read", environment="development")["revision"] != revision:
            raise Refused()
        with broker.lock:
            if version != _activation(broker, client.owner):
                raise Refused()
        output["elapsedUpperMs"] = max(0, (broker._now()[1] - start) * 1000)
        return output


def _render(data):
    parts = ['<!doctype html><meta charset="utf-8"><title>Compare protections</title>',
             '<h1>Compare protections</h1><a href="/editor">Open Sanitizer editor</a>',
             f'<p>Processing upper bound {float(data["elapsedUpperMs"]):.1f} ms</p>']
    for name in ("dom", "snapshot", "image"):
        group = data[name]
        parts.append(f'<h2>{name.upper()}</h2>')
        for label in ("original", "active", "draft"):
            value = group[label]
            parts.append(f'<h3>{label.title()}</h3>')
            if name == "image":
                mime, encoded = ("png", value) if label == "original" else ("jpeg", value["jpeg"])
                parts.append(f'<img alt="{label}" src="data:image/{mime};base64,{escape(encoded)}">')
            else:
                parts.append("<pre>" + escape(json.dumps(value, ensure_ascii=False, indent=2)) + "</pre>")
        parts.append("<details><summary>Draft rule matches</summary><pre>" +
                     escape(json.dumps(group["matches"])) + "</pre></details>")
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

    @router.get("/sanitizer/compare")
    def comparison(request: Request, identity=Depends(principal)):
        if (not identity or identity != client.owner
                or request.headers.get("sec-fetch-site") != "same-origin"):
            raise HTTPException(403, "human_owner_required")
        try:
            return HTMLResponse(_render(capture()), headers={
                "Cache-Control": "no-store", "Referrer-Policy": "no-referrer",
                "Content-Security-Policy": "default-src 'none'; img-src data:; frame-ancestors 'none'; base-uri 'none'",
            })
        except Exception:
            raise HTTPException(409, "Comparison unavailable") from None
