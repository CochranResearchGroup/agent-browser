"""Exercise the real shared editor and active Chromium page using synthetic data."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import subprocess
import threading
from tempfile import TemporaryDirectory
from urllib.parse import parse_qsl, urlsplit
import unittest

from fastapi import FastAPI, Request
from fastapi.testclient import TestClient
from playwright.sync_api import expect
from sanitizer.delivery import Broker, Identity, Refused
from sanitizer.management import Management
from sanitizer_editor.web import standalone_editor

from handoff import compare, mount, viewer_tools
from operator_status import OperatorStatus
from test_protected import fixture
from test_workflow import invoke


ORIGIN = "https://sanitizer-editor.test"
DASHBOARD = "https://browser-dashboard.test"
OPERATOR_STATUS = "/api/operator/sanitizer/status"
PROJECT = Path(__file__).resolve().parents[2]
PAGE = {"url": "https://example.invalid/demo", "title": "Demo"}
OWNER = Identity("human", "demo", "editor", "owner-editor")
OTHER = Identity("human", "other", "editor", "other-editor")
RULES = [
    {"name": "Baseline", "rules": [{"search": "MarkerABC", "replace": "Baseline"}]},
    {
        "name": "Shared page rule",
        "apps": ["agent-browser", "scrapaper"],
        "context": "browser",
        "scope": {"url": {"mode": "regex", "match_case": True,
                          "value": r"\Ahttps://example\.invalid/demo\Z"}},
        "rules": [{"search": "Baseline", "replace": "PageOriginal"}],
    },
]


def principal(request: Request):
    # This header is only inserted by the local fixture's test ingress.
    return request.headers.get("x-fixture-human", "")


def editor_app(management, identity):
    def manage(operation, **args):
        return management.request(identity, identity.user, operation, **args)

    manage.owner = identity.user
    return standalone_editor(manage, principal), manage


def dashboard_bundle(directory):
    subprocess.run(
        ["node", "-e", """
            const { buildWorkspaceViewportFixture } = require('./scripts/lib/workspace-viewport-browser-fixture.cjs');
            const path = require('node:path');
            const root = process.cwd();
            buildWorkspaceViewportFixture(root, path.join(root, 'scripts/fixtures/compact-native-workspace.tsx'),
                process.argv[1]).catch(error => { console.error(error); process.exitCode = 1; });
        """, directory],
        cwd=PROJECT, check=True, timeout=45,
    )
    return (Path(directory) / "bundle.js").read_bytes()


@contextmanager
def native_ingress(http, shell):
    """Use a real loopback request so the comparison sees Chrome fetch metadata."""
    class Ingress(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/viewer":
                return self.send_document(200, {"content-type": "text/html"}, shell.encode())
            self.forward()

        def do_POST(self):
            self.forward()

        def forward(self):
            headers = {name: self.headers[name] for name in
                       ("Origin", "X-Sanitizer-CSRF", "Sec-Fetch-Site") if name in self.headers}
            headers["x-fixture-human"] = OWNER.user
            data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            reply = http.request(self.command, origin + self.path, headers=headers, content=data)
            self.send_document(reply.status_code, reply.headers, reply.content)

        def send_document(self, status, headers, content):
            self.send_response(status)
            for name, value in headers.items():
                if name.lower() != "content-length":
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(content)))
            self.end_headers()
            self.wfile.write(content)

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Ingress) as server:
        origin = f"http://127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield origin
        finally:
            server.shutdown()
            thread.join()


class DashboardEditorTest(unittest.TestCase):
    def test_shared_page_rule_apply_and_rollback(self):
        with fixture() as (session, observed_page, broker), TemporaryDirectory() as directory:
            production = Broker(Path(directory) / "production", lambda: (10, 11))
            self.addCleanup(production.db.close)
            management = Management(broker, production, bytes(32))
            _, owner = editor_app(management, OWNER)
            app = FastAPI()
            comparison = {}
            mount(app, owner, principal, lambda: comparison)
            deployment_url = ORIGIN + "/editor"
            status = OperatorStatus("demo", "alice-browser", "alice", session,
                                    editor_url=deployment_url)
            bundle = dashboard_bundle(directory)
            shell = viewer_tools(Path(os.environ["P318_VIEWER_SHELL"]).read_text())
            revision = owner("save", revision=None, lists=RULES)["revision"]
            owner("activate", revision=revision, environment="development")
            other_app, other = editor_app(management, OTHER)
            other_revision = other("save", revision=None, lists=[
                {"name": "Other collection", "rules": [{"search": "MarkerABC", "replace": "Other"}]},
            ])["revision"]
            other("activate", revision=other_revision, environment="development")

            def button_name():
                rows = session.command(["snapshot"])["result"]
                return next(row["name"] for row in rows if row["role"] == "button")

            def identities(user, application):
                host = Identity("host", user, application, "session")
                return host, Identity("agent", *host.binding)

            def observe(user, application, page):
                host, agent = identities(user, application)
                return broker.redeem(agent, broker.capture(host, "MarkerABC", page=page))

            def observe_and_click(cli):
                rows = cli("snapshot")
                button = next(row for row in rows if row["role"] == "button")
                self.assertEqual(button["name"], "PageOriginal")
                self.assertEqual(cli("get", "text", button["ref"]), "PageOriginal")
                self.assertTrue(cli("screenshot")["jpeg"])
                self.assertTrue(cli("click", button["ref"])["clicked"])

            observed_page.locator("button").evaluate("(b)=>b.style.font='bold 48px Arial'")
            invoke(session, observe_and_click)
            self.assertEqual(observed_page.evaluate("window.calls"), 1)
            with (
                TestClient(app, base_url=ORIGIN) as http,
                TestClient(other_app, base_url=ORIGIN) as other_http,
                native_ingress(http, shell) as native,
            ):
                self.assertEqual(http.get("/editor").status_code, 403)
                self.assertEqual(http.get("/editor", headers={"x-fixture-human": OTHER.user}).status_code, 403)
                other_http.cookies.set("sanitizer_csrf", "other-fixture")
                other_headers = {"x-fixture-human": OTHER.user, "origin": ORIGIN, "x-sanitizer-csrf": "other-fixture"}
                self.assertEqual(other_http.post("/editor/read", headers=other_headers, json={}).json()["lists"][0]["name"],
                                 "Other collection")
                http.cookies.set("sanitizer_csrf", "owner-fixture")

                def forward(route):
                    request = route.request
                    url = urlsplit(request.url)
                    if f"{url.scheme}://{url.netloc}" == native:
                        return route.continue_()
                    if url.hostname == "browser-dashboard.test":
                        if url.path == "/":
                            return route.fulfill(content_type="text/html; charset=utf-8",
                                body='<div id="root"></div><script src="/bundle.js"></script>')
                        if url.path == "/bundle.js":
                            return route.fulfill(content_type="application/javascript; charset=utf-8", body=bundle)
                        if url.path == OPERATOR_STATUS:
                            query = dict(parse_qsl(url.query, strict_parsing=True))
                            result = status.command(dict(query, owner=OWNER.user)).get("result")
                            return route.fulfill(status=200 if result else 404, json=result or {},
                                                 headers={"cache-control": "no-store"})
                        return route.abort()
                    if url.hostname != "sanitizer-editor.test":
                        return route.abort()
                    headers = {name: value for name, value in request.all_headers().items()
                               if name in {"origin", "x-sanitizer-csrf", "sec-fetch-site"}}
                    headers["x-fixture-human"] = OWNER.user
                    reply = http.request(request.method, request.url, headers=headers, content=request.post_data_buffer)
                    return route.fulfill(status=reply.status_code, headers=dict(reply.headers), body=reply.content)

                context = observed_page.context.browser.new_context()
                try:
                    context.add_cookies([
                        {"name": "sanitizer_csrf", "value": "owner-fixture", "url": origin}
                        for origin in (ORIGIN, native)
                    ])
                    context.set_default_timeout(6000)
                    context.route("**/*", forward)
                    dashboard = context.new_page()
                    with dashboard.expect_response(
                        lambda response: OPERATOR_STATUS in response.url and response.status == 404
                    ):
                        dashboard.goto(DASHBOARD + "/?browser=alice-browser&tab=bob&session=bob-session")
                    dashboard.get_by_role("button", name="Sanitizer: Unknown or unconfigured").click()
                    expect(dashboard.get_by_role("link", name="Open Sanitizer editor")).to_have_count(0)
                    dashboard.goto(DASHBOARD + "/?browser=alice-browser&tab=alice&session=alice-session")
                    dashboard.get_by_role("button", name="Sanitizer: Protected").click()
                    editor_link = dashboard.get_by_role("link", name="Open Sanitizer editor")
                    expect(editor_link).to_have_attribute("href", deployment_url)
                    with dashboard.expect_popup() as opened:
                        editor_link.click()
                    editor = opened.value
                    expect(editor).to_have_url(deployment_url)

                    viewer = context.new_page()
                    viewer.goto(native + "/viewer")
                    # The pinned native shell has no desktop transport in this fixture.
                    viewer.locator("#settings-panel").evaluate("(p)=>p.hidden=false")
                    with viewer.expect_popup() as native_editor:
                        viewer.get_by_role("link", name="Open Sanitizer editor").click()
                    expect(native_editor.value).to_have_url(native + "/editor")
                    expect(native_editor.value.locator("[data-save-status]")).to_have_text("Applied")
                    native_editor.value.close()
                    progress = editor.locator("[data-save-status]")
                    expect(progress).to_have_text("Applied")
                    editor.locator("[data-set-list]").select_option(index=1)
                    editor.get_by_label("Replacement text", exact=True).fill("PageEdited")
                    expect(progress).to_contain_text("Draft saved")
                    self.assertEqual(button_name(), "PageOriginal")

                    comparison.update(compare(session.host, owner))
                    with viewer.expect_popup() as opened_comparison:
                        viewer.get_by_role("link", name="Compare protections").click()
                    comparison_page = opened_comparison.value
                    expect(comparison_page).to_have_url(native + "/sanitizer/compare")
                    expect(comparison_page.get_by_role(
                        "heading", name="Compare protections", exact=True)).to_be_visible()
                    for name in ("MarkerABC", "PageOriginal", "PageEdited"):
                        expect(comparison_page.locator("pre").get_by_text(
                            f'"{name}"', exact=True).first).to_be_visible()
                    comparison_page.close()

                    host, agent = identities(OWNER.user, "agent-browser")
                    pending = broker.capture(host, "MarkerABC", page=PAGE)
                    editor.get_by_role("button", name="Apply changes").click()
                    expect(progress).to_have_text("Applied")
                    with self.assertRaises(Refused):
                        broker.redeem(agent, pending)
                    resumed = invoke(session, lambda cli: cli("snapshot"))
                    self.assertEqual(next(r["name"] for r in resumed if r["role"] == "button"), "PageEdited")
                    self.assertEqual(observed_page.evaluate("window.calls"), 1)
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE), "PageEdited")
                    self.assertEqual(observe(OWNER.user, "agent-browser", dict(PAGE, url=PAGE["url"] + "/other")),
                                     "Baseline")
                    self.assertEqual(observe(OTHER.user, "agent-browser", PAGE), "Other")
                    self.assertEqual(observed_page.url, PAGE["url"])

                    pending = broker.capture(host, "MarkerABC", page=PAGE)
                    editor.get_by_role("button", name="Rollback").click()
                    expect(progress).to_contain_text("Draft saved")
                    with self.assertRaises(Refused):
                        broker.redeem(agent, pending)
                    self.assertEqual(button_name(), "PageOriginal")
                    self.assertEqual(observed_page.url, PAGE["url"])
                finally:
                    context.close()


if __name__ == "__main__":
    unittest.main()
