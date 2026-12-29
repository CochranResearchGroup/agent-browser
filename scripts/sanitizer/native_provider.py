"""Private Native viewer editor for one owner-supervised disposable seat."""

from dataclasses import dataclass
import re
import secrets
from urllib.parse import urlsplit

from fastapi import FastAPI, Request
from fastapi.responses import Response

from handoff import PRIVATE_HEADERS, ViewerSelection, _mount_viewer, compare


@dataclass(frozen=True)
class NativeLease:
    """The handoff registry's unique current selection, including its selection epoch."""

    handoff: str
    slot: int
    generation: int
    viewer: str
    selected: ViewerSelection


def native_provider(supervisor, client, *, origin, token, current_lease):
    """Serve only on private loopback behind the authenticated Native gateway.

    current_lease(viewer) runs on the browser owner thread. The gateway verifies
    transport liveness. The handoff owner must return no lease on
    ambiguity, revocation or loss of the active Native transport. It supplies the
    expected page independently of request fields and the agent's current page.
    """
    parts = urlsplit(origin)
    if (not parts.hostname or parts.username is not None or origin != "https://" + parts.netloc
            or type(token) is not str or len(token) < 32 or not token.isascii() or not token.isprintable()):
        raise ValueError("private Native gateway configuration required")
    app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None, redirect_slashes=False)
    bearer = ("Bearer " + token).encode("ascii")
    csrf = {}

    @app.middleware("http")
    async def gateway(request: Request, call_next):
        headers = request.headers
        denied = Response(status_code=403, headers=PRIVATE_HEADERS)
        if (len(headers.getlist("authorization")) != 1
                or not secrets.compare_digest(headers["authorization"].encode("latin1"), bearer)
                or headers.getlist("x-remote-view-origin") != [origin]
                or headers.getlist("x-remote-view-operator") != [client.owner]
                or headers.getlist("sec-fetch-site") != ["same-origin"]):
            return denied
        # The editor's Origin check uses the configured human origin, never Host
        # or a caller-selected forwarded host on the private transport.
        request.scope["scheme"] = "https"
        request.scope["headers"] = [(k, v) for k, v in request.scope["headers"] if k != b"host"]
        request.scope["headers"].append((b"host", parts.netloc.encode("ascii")))
        if request.method == "POST":
            expected = csrf.get(request.url.path.rsplit("/", 1)[0])
            if (not expected or headers.getlist("origin") != [origin]
                    or headers.getlist("cookie") != ["sanitizer_csrf=" + expected]
                    or headers.getlist("x-sanitizer-csrf") != [expected]):
                return denied
        response = await call_next(request)
        if request.method == "GET" and response.status_code == 200 and request.url.path.endswith("/editor"):
            path = request.url.path
            if path not in csrf:
                csrf.clear()
                csrf[path] = secrets.token_hex(32)
            response.set_cookie("sanitizer_csrf", csrf[path], path=path, secure=True, samesite="strict")
        return response

    def principal():
        return client.owner

    def selection(request, viewer):
        def resolve(owner):
            lease = current_lease(viewer)
            if (not isinstance(lease, NativeLease) or not re.fullmatch("[0-9a-f]{32}", viewer)
                    or viewer != lease.viewer or not lease.handoff
                    or request.headers.getlist("x-remote-view-handoff") != [lease.handoff]
                    or request.headers.getlist("x-remote-view-slot") != [str(lease.slot)]
                    or request.headers.getlist("x-remote-view-generation") != [str(lease.generation)]
                    or owner.selection(lease.selected.generation) != lease.selected
                    or current_lease(viewer) != lease):
                raise PermissionError
            return lease.selected

        return supervisor.dispatch(resolve)

    def production(operation, **kwargs):
        return client(operation, **kwargs)

    production.owner = client.owner
    production.environment = "production"

    def capture(bound):
        def snapshot(owner):
            if owner.selection(bound.generation) != bound:
                raise PermissionError
            status, _ = owner.operator_session()
            return compare(status.session, production, bound)

        return supervisor.dispatch(snapshot)

    _mount_viewer(app, production, principal, selection, capture)
    return app
