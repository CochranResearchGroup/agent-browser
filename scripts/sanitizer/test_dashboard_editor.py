"""Exercise the real shared editor and active Chromium page using synthetic data."""
import os
from pathlib import Path
from handoff import viewer_tools
from test_workflow import invoke
from tempfile import TemporaryDirectory
import unittest

from fastapi import Request
from fastapi.testclient import TestClient
from playwright.sync_api import expect
from sanitizer.delivery import Broker, Identity, Refused
from sanitizer.management import Management
from sanitizer_editor.web import standalone_editor

from test_protected import fixture


ORIGIN = "https://sanitizer-editor.test"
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


class DashboardEditorTest(unittest.TestCase):
    def test_shared_page_rule_apply_and_rollback(self):
        with fixture() as (session, observed_page, broker), TemporaryDirectory() as directory:
            production = Broker(Path(directory) / "production", lambda: (10, 11))
            self.addCleanup(production.db.close)
            management = Management(broker, production, bytes(32))
            app, owner = editor_app(management, OWNER)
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
            with TestClient(app, base_url=ORIGIN) as http, TestClient(other_app, base_url=ORIGIN) as other_http:
                self.assertEqual(http.get("/editor").status_code, 403)
                self.assertEqual(http.get("/editor", headers={"x-fixture-human": OTHER.user}).status_code, 403)
                other_http.cookies.set("sanitizer_csrf", "other-fixture")
                other_headers = {"x-fixture-human": OTHER.user, "origin": ORIGIN, "x-sanitizer-csrf": "other-fixture"}
                self.assertEqual(other_http.post("/editor/read", headers=other_headers, json={}).json()["lists"][0]["name"],
                                 "Other collection")
                http.cookies.set("sanitizer_csrf", "owner-fixture")

                def forward(route):
                    request = route.request
                    if request.url == ORIGIN + "/viewer":
                        shell = '<aside id="settings-panel" hidden></aside>'
                        if "P318_VIEWER_SHELL" in os.environ:
                            shell = Path(os.environ["P318_VIEWER_SHELL"]).read_text()
                        return route.fulfill(content_type="text/html", body=viewer_tools(shell))
                    if not request.url.startswith(ORIGIN + "/editor"):
                        return route.abort()
                    headers = {name: value for name, value in request.headers.items()
                               if name in {"origin", "x-sanitizer-csrf"}}
                    headers["x-fixture-human"] = OWNER.user
                    reply = http.request(request.method, request.url, headers=headers, content=request.post_data_buffer)
                    route.fulfill(status=reply.status_code, headers=dict(reply.headers), body=reply.content)

                context = observed_page.context.browser.new_context()
                try:
                    context.add_cookies([{"name": "sanitizer_csrf", "value": "owner-fixture", "url": ORIGIN}])
                    context.set_default_timeout(6000)
                    context.route("**/*", forward)
                    viewer = context.new_page()
                    viewer.goto(ORIGIN + "/viewer")
                    # Native shell fixture has no desktop transport or viewer scripts.
                    viewer.locator("#settings-panel").evaluate("(p)=>p.hidden=false")
                    with context.expect_page() as opened:
                        viewer.get_by_role("link", name="Open Sanitizer editor").click()
                    editor = opened.value
                    progress = editor.locator("[data-save-status]")
                    expect(progress).to_have_text("Applied")
                    editor.locator("[data-set-list]").select_option(index=1)
                    editor.get_by_label("Replacement text", exact=True).fill("PageEdited")
                    expect(progress).to_contain_text("Draft saved")
                    self.assertEqual(button_name(), "PageOriginal")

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
