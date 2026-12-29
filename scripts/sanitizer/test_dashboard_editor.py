"""Exercise the real shared editor and active Chromium page using synthetic data."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from http.cookies import SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import ssl
import subprocess
import threading
from tempfile import TemporaryDirectory
from urllib.parse import parse_qsl, urlsplit
import unittest

from fastapi import FastAPI, Request
from fastapi.testclient import TestClient
from playwright.sync_api import expect, sync_playwright
from sanitizer.agent_browser import _identity
from sanitizer.delivery import Broker, Identity, Refused
from sanitizer.management import Management
from sanitizer_editor.web import standalone_editor

from handoff import ViewerSelection, compare, mount, viewer_tools
from operator_status import OperatorStatus
from test_protected import fixture
from test_workflow import invoke


ORIGIN = "https://sanitizer-editor.test"
DASHBOARD = "https://browser-dashboard.test"
OPERATOR_STATUS = "/api/operator/sanitizer/status"
DIAGNOSTICS = "/sanitizer/diagnostics"
COMPARISON = "/sanitizer/compare"
PROJECT = Path(__file__).resolve().parents[2]
PAGE = {"url": "https://example.invalid/demo", "title": "Demo"}
PROFILE = "demo"
LINKED_PROFILE = "work"
OWNER = Identity("human", "demo", "editor", "owner-editor")
OTHER = Identity("human", "other", "editor", "other-editor")
RULES = [
    {"name": "Baseline", "rules": [{"search": "MarkerABC", "replace": "Baseline"}]},
    {
        "name": "Shared page rule",
        "app": "agent-browser",
        "profile_ids": [PROFILE],
        "link_id": "1" * 32,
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
def bound_page():
    """Keep capture and host operations on the page's owning thread."""
    with ThreadPoolExecutor(max_workers=1) as gate:
        stack = ExitStack()

        def on_page(action, *args):
            return gate.submit(action, *args).result(timeout=90)

        try:
            session, page, broker = on_page(stack.enter_context, fixture())
            yield on_page, session, page, broker
        finally:
            on_page(stack.close)


@contextmanager
def operator_ingress(http, shell, directory):
    """Use real HTTPS requests so the editor sees Chrome's fetch metadata."""
    shells = {"/viewer": shell} if isinstance(shell, str) else shell
    class Ingress(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path in shells:
                if not self.is_owner():
                    return self.send_document(403, {"content-type": "text/plain"}, b"Owner required")
                return self.send_document(200, {"content-type": "text/html"}, shells[self.path].encode())
            self.forward()

        def do_POST(self):
            self.forward()

        def is_owner(self):
            cookies = SimpleCookie(self.headers.get("Cookie", ""))
            operator = cookies.get("fixture_operator")
            return operator is not None and operator.value == "synthetic-human-session"

        def forward(self):
            headers = {name: self.headers[name] for name in
                       ("Origin", "X-Sanitizer-CSRF", "Sec-Fetch-Site", "Cookie") if name in self.headers}
            if self.is_owner():
                headers["x-fixture-human"] = OWNER.user
            data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            reply = http.request(self.command, origin + self.path, headers=headers, content=data,
                                 follow_redirects=False)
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

    certificate = Path(directory) / "fixture.pem"
    key = Path(directory) / "fixture.key"
    subprocess.run([
        "openssl", "req", "-new", "-newkey", "rsa:2048", "-x509", "-nodes", "-days", "1",
        "-subj", "/CN=127.0.0.1", "-keyout", str(key), "-out", str(certificate),
    ], check=True, capture_output=True, timeout=10)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(certificate, key)
    with ThreadingHTTPServer(("127.0.0.1", 0), Ingress) as server:
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        origin = f"https://127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            yield origin
        finally:
            server.shutdown()
            thread.join()


def page_key(page):
    cdp = page.context.new_cdp_session(page)
    try:
        return _identity(cdp)
    finally:
        cdp.detach()


class DashboardEditorTest(unittest.TestCase):
    def test_shared_page_rule_apply_and_rollback(self):
        with bound_page() as (on_page, session, observed_page, broker), TemporaryDirectory() as directory:
            production = Broker(Path(directory) / "production", lambda: (10, 11))
            self.addCleanup(production.db.close)
            management = Management(broker, production, bytes(32))
            _, owner = editor_app(management, OWNER)
            app = FastAPI()
            captures = []

            def private_capture(selection=None):
                comparison = on_page(compare, session, owner, selection)
                captures.append(comparison)
                return comparison

            binding = ViewerSelection(
                owner=OWNER.user, browser="alice-browser", application="agent-browser",
                session="session", profile=PROFILE, page_key=on_page(page_key, observed_page),
                generation="native-presentation-one",
            )
            mount(app, owner, principal, private_capture,
                  viewer_selection=lambda request, viewer: binding if viewer == "native-one" else None,
                  viewer_capture=private_capture)
            bundle = dashboard_bundle(directory)
            shell = viewer_tools(Path(os.environ["P318_VIEWER_SHELL"]).read_text(), "native-one")
            revision = owner("save", revision=None, lists=RULES)["revision"]
            owner("activate", revision=revision, environment="development")
            other_app, other = editor_app(management, OTHER)
            other_revision = other("save", revision=None, lists=[
                {"name": "Other collection", "rules": [{"search": "MarkerABC", "replace": "Other"}]},
            ])["revision"]
            other("activate", revision=other_revision, environment="development")

            def button_name():
                rows = on_page(session.command, ["snapshot"])["result"]
                return next(row["name"] for row in rows if row["role"] == "button")

            def identities(user, application):
                host = Identity("host", user, application, "session")
                return host, Identity("agent", *host.binding)

            def observe(user, application, page, profile=PROFILE):
                host, agent = identities(user, application)
                return broker.redeem(agent, broker.capture(host, "MarkerABC", page=page, context="browser", profile_id=profile))

            def observe_and_click(cli):
                rows = cli("snapshot")
                button = next(row for row in rows if row["role"] == "button")
                self.assertEqual(button["name"], "PageOriginal")
                self.assertEqual(cli("get", "text", button["ref"]), "PageOriginal")
                self.assertTrue(cli("screenshot")["jpeg"])
                self.assertTrue(cli("click", button["ref"])["clicked"])

            on_page(lambda: observed_page.locator("button").evaluate("(b)=>b.style.font='bold 48px Arial'"))
            on_page(invoke, session, observe_and_click)
            self.assertEqual(on_page(observed_page.evaluate, "window.calls"), 1)
            with (
                TestClient(app, base_url=ORIGIN) as http,
                TestClient(other_app, base_url=ORIGIN) as other_http,
                operator_ingress(http, shell, directory) as operator_origin,
                sync_playwright() as playwright,
            ):
                deployment_url = operator_origin + "/editor"
                status = OperatorStatus("demo", "alice-browser", "alice", session,
                                        editor_url=deployment_url, preview_url=operator_origin + DIAGNOSTICS)
                self.assertEqual(http.get("/editor").status_code, 403)
                self.assertEqual(http.get("/editor", headers={"x-fixture-human": OTHER.user}).status_code, 403)
                owner_headers = {"x-fixture-human": OWNER.user}
                agent = Identity("agent", OWNER.user, "agent-browser", "same-owner-agent")
                with self.assertRaises(Refused):
                    management.request(agent, OWNER.user, "read")
                agent_headers = {"sec-fetch-site": "same-origin", "x-fixture-agent": agent.user}
                self.assertEqual(http.get("/editor", headers=agent_headers).status_code, 403)
                self.assertEqual(http.get(DIAGNOSTICS, headers=agent_headers).status_code, 403)
                self.assertEqual(http.get(COMPARISON, headers=agent_headers).status_code, 403)
                self.assertEqual(http.get(COMPARISON, headers=owner_headers).status_code, 403)
                diagnostics = http.get(DIAGNOSTICS, headers=owner_headers)
                self.assertEqual(diagnostics.status_code, 200)
                self.assertEqual(diagnostics.headers["cache-control"], "no-store")
                self.assertNotIn("MarkerABC", diagnostics.text)
                self.assertEqual(captures, [])
                other_http.cookies.set("sanitizer_csrf", "other-fixture")
                other_headers = {"x-fixture-human": OTHER.user, "origin": ORIGIN, "x-sanitizer-csrf": "other-fixture"}
                self.assertEqual(other_http.post("/editor/read", headers=other_headers, json={}).json()["lists"][0]["name"],
                                 "Other collection")
                http.cookies.set("sanitizer_csrf", "owner-fixture")
                dashboard_granted = True

                def forward(route):
                    request = route.request
                    url = urlsplit(request.url)
                    if f"{url.scheme}://{url.netloc}" == operator_origin:
                        return route.continue_()
                    if url.hostname == "browser-dashboard.test":
                        if url.path == "/":
                            return route.fulfill(content_type="text/html; charset=utf-8",
                                body='<div id="root"></div><script src="/bundle.js"></script>')
                        if url.path == "/bundle.js":
                            return route.fulfill(content_type="application/javascript; charset=utf-8", body=bundle)
                        if url.path == OPERATOR_STATUS:
                            query = dict(parse_qsl(url.query, strict_parsing=True))
                            if not dashboard_granted:
                                return route.fulfill(status=403, json={"previewUrl": status.preview_url},
                                                     headers={"cache-control": "no-store"})
                            result = on_page(status.command, dict(query, owner=OWNER.user)).get("result")
                            return route.fulfill(status=200 if result else 404, json=result or {},
                                                 headers={"cache-control": "no-store"})
                        return route.abort()
                    return route.abort()

                browser = playwright.chromium.launch(executable_path="/opt/google/chrome/chrome")
                context = browser.new_context(ignore_https_errors=True)
                try:
                    for target in (deployment_url, operator_origin + DIAGNOSTICS, operator_origin + COMPARISON):
                        denied = context.request.get(target, headers={"x-fixture-human": OWNER.user})
                        self.assertEqual(denied.status, 403)
                        self.assertNotIn("MarkerABC", denied.text())
                    context.add_cookies([
                        {"name": "fixture_operator", "value": "synthetic-human-session", "url": operator_origin},
                        {"name": "sanitizer_csrf", "value": "owner-fixture", "url": operator_origin},
                    ])
                    context.set_default_timeout(6000)
                    context.route("**/*", forward)
                    dashboard = context.new_page()
                    # Cold bundle load and its first status request share the navigation
                    # budget. Subsequent controls retain the shorter interaction timeout.
                    with dashboard.expect_response(
                        lambda response: OPERATOR_STATUS in response.url and response.status == 404,
                        timeout=30_000,
                    ):
                        dashboard.goto(DASHBOARD + "/?browser=alice-browser&tab=bob&session=bob-session",
                                       timeout=30_000)
                    dashboard.get_by_role("button", name="Sanitizer: Unknown or unconfigured").click()
                    expect(dashboard.get_by_role("link", name="Open Sanitizer editor")).to_have_count(0)
                    dashboard.goto(DASHBOARD + "/?browser=alice-browser&tab=alice&session=alice-session")
                    dashboard.get_by_role("button", name="Sanitizer: Protected").click()
                    dashboard.get_by_role("tab", name="Rules and lists").click()
                    editor_link = dashboard.get_by_role("link", name="Open Sanitizer editor")
                    expect(editor_link).to_have_attribute("href", deployment_url)
                    with dashboard.expect_popup() as opened:
                        editor_link.click()
                    editor = opened.value
                    expect(editor).to_have_url(deployment_url)

                    viewer = context.new_page()
                    viewer.goto(operator_origin + "/viewer")
                    # The pinned native shell has no desktop transport in this fixture.
                    viewer.locator("#settings-panel").evaluate("(p)=>p.hidden=false")
                    with viewer.expect_popup() as native_editor:
                        viewer.get_by_role("link", name="Sanitizer", exact=True).click()
                    viewer_context = operator_origin + "/sanitizer/viewer/native-one/" + binding.context_id("native-one")
                    expect(native_editor.value).to_have_url(viewer_context + "/editor?presentation=panel")
                    expect(native_editor.value.locator("[data-panel-context]")).to_have_text(
                        "Demo · https://example.invalid/demo")
                    expect(native_editor.value.locator("[data-save-status]")).to_have_text("Applied")
                    native_editor.value.close()
                    progress = editor.locator("[data-save-status]")
                    expect(progress).to_have_text("Applied")
                    editor.locator("[data-set-list]").select_option(index=1)
                    editor.get_by_label("Assignment application ID").fill("scrapaper")
                    editor.get_by_label("Assignment browser profile ID").fill(LINKED_PROFILE)
                    with editor.expect_response("**/editor/save"):
                        editor.get_by_role("button", name="Assign list").click()
                    editor.get_by_label("Title", exact=True).fill("Demo")
                    editor.get_by_label("Replacement text", exact=True).fill("PageEdited")
                    expect(progress).to_contain_text("Draft saved")
                    self.assertEqual(button_name(), "PageOriginal")
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE, LINKED_PROFILE), "Baseline")
                    impact = editor.locator("[data-impact-results]")
                    expect(impact).to_contain_text("Agent Browser · Profiles demo")
                    expect(impact).to_contain_text("ScraPaper · Profiles work")
                    expect(impact).to_contain_text("Matching title and url")
                    expect(editor.locator("[data-version-history]")).to_contain_text("Version 2 · active")

                    dashboard.get_by_role("tab", name="Diagnostics and previews").click()
                    with dashboard.expect_popup() as diagnostics_opened:
                        dashboard.get_by_role("link", name="Open private previews").click()
                    diagnostics_page = diagnostics_opened.value
                    expect(diagnostics_page).to_have_url(operator_origin + DIAGNOSTICS)
                    captures_before = len(captures)
                    diagnostics_page.get_by_role("link", name="Compare selected tab").click()
                    expect(diagnostics_page).to_have_url(operator_origin + COMPARISON)
                    expect(diagnostics_page.get_by_text("Active rule matches", exact=True)).to_have_count(3)
                    expect(diagnostics_page.get_by_text("Draft rule matches", exact=True)).to_have_count(3)
                    self.assertEqual(len(captures), captures_before + 1)
                    comparison = captures[-1]
                    for channel in ("dom", "snapshot", "image"):
                        details = comparison[channel]
                        self.assertTrue(details["activeMatches"])
                        self.assertTrue(details["draftMatches"])
                        self.assertGreater(details["activeMs"], 0)
                        self.assertGreater(details["draftMs"], 0)
                    self.assertEqual([comparison["dom"][variant] for variant in ("original", "active", "draft")],
                                     ["MarkerABC", "PageOriginal", "PageEdited"])
                    self.assertNotEqual(comparison["image"]["active"]["jpeg"], comparison["image"]["draft"]["jpeg"])
                    diagnostics_page.close()
                    preview_link = dashboard.get_by_role("link", name="Open private previews")
                    expect(preview_link).to_be_visible()
                    dashboard_granted = False
                    with dashboard.expect_response(
                        lambda response: OPERATOR_STATUS in response.url and response.status == 403
                    ):
                        dashboard.evaluate("window.dispatchEvent(new Event('focus'))")
                    expect(preview_link).to_have_count(0)
                    dashboard_granted = True
                    dashboard.evaluate("window.dispatchEvent(new Event('focus'))")
                    expect(preview_link).to_be_visible()
                    dashboard.evaluate("""() => {
                        history.replaceState({}, '', '/?browser=alice-browser&tab=bob&session=bob-session');
                        window.dispatchEvent(new Event('agent-browser-dashboard-workspace-selection-change'));
                    }""")
                    expect(preview_link).to_have_count(0)
                    with viewer.expect_popup() as opened_comparison:
                        viewer.get_by_role("link", name="Compare protections").click()
                    comparison_page = opened_comparison.value
                    expect(comparison_page).to_have_url(viewer_context + "/compare")
                    expect(comparison_page.get_by_role(
                        "heading", name="Compare protections", exact=True)).to_be_visible()
                    for name in ("MarkerABC", "PageOriginal", "PageEdited"):
                        expect(comparison_page.locator("pre").get_by_text(
                            f'"{name}"', exact=True).first).to_be_visible()
                    comparison_page.close()

                    host, agent = identities(OWNER.user, "agent-browser")
                    pending = broker.capture(host, "MarkerABC", page=PAGE, context="browser", profile_id=PROFILE)
                    editor.get_by_role("button", name="Apply changes").click()
                    expect(progress).to_have_text("Applied")
                    with self.assertRaises(Refused):
                        broker.redeem(agent, pending)
                    resumed = on_page(invoke, session, lambda cli: cli("snapshot"))
                    self.assertEqual(next(r["name"] for r in resumed if r["role"] == "button"), "PageEdited")
                    self.assertEqual(on_page(observed_page.evaluate, "window.calls"), 1)
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE, LINKED_PROFILE), "PageEdited")
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE, "unlinked"), "Baseline")
                    self.assertEqual(observe(OWNER.user, "agent-browser", PAGE, "unlinked"), "Baseline")
                    expect(editor.locator("[data-version-history]")).to_contain_text("Version 2 · previous")
                    self.assertEqual(observe(OWNER.user, "agent-browser", dict(PAGE, url=PAGE["url"] + "/other")),
                                     "Baseline")
                    self.assertEqual(observe(OWNER.user, "agent-browser", dict(PAGE, url="https://elsewhere.invalid/demo")),
                                     "Baseline")
                    self.assertEqual(observe(OWNER.user, "agent-browser", dict(PAGE, title="Another")), "Baseline")
                    self.assertEqual(observe(OWNER.user, "another-app", PAGE), "Baseline")
                    self.assertEqual(observe(OTHER.user, "agent-browser", PAGE), "Other")
                    self.assertEqual(on_page(lambda: observed_page.url), PAGE["url"])

                    pending = broker.capture(host, "MarkerABC", page=PAGE, context="browser", profile_id=PROFILE)
                    editor.get_by_role("button", name="Rollback linked rules").click()
                    expect(progress).to_contain_text("Draft saved")
                    with self.assertRaises(Refused):
                        broker.redeem(agent, pending)
                    self.assertEqual(button_name(), "PageOriginal")
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE, LINKED_PROFILE), "PageOriginal")
                    self.assertEqual(observe(OWNER.user, "scrapaper", PAGE, "unlinked"), "Baseline")
                    self.assertEqual(on_page(lambda: observed_page.url), PAGE["url"])
                    on_page(observed_page.evaluate, "document.title = 'Changed outside the authorized page'")
                    captures_before = len(captures)
                    stale = http.get(COMPARISON, headers=owner_headers | {"sec-fetch-site": "same-origin"})
                    self.assertEqual(stale.status_code, 409)
                    self.assertNotIn("MarkerABC", stale.text)
                    self.assertEqual(len(captures), captures_before)
                finally:
                    context.close()
                    browser.close()


if __name__ == "__main__":
    unittest.main()
