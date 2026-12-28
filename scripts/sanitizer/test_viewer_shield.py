"""Public Native viewer handoff routes using synthetic owner bindings."""
from dataclasses import replace
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from fastapi import FastAPI
from fastapi.testclient import TestClient

from playwright.sync_api import expect, sync_playwright
from sanitizer.delivery import Broker
from sanitizer.management import Management

from gateway import Policy
from handoff import ViewerSelection, compare, mount, viewer_tools
from test_dashboard_editor import (ORIGIN, OWNER, bound_page, editor_app, operator_ingress,
                                   page_key, principal)


VIEWER = "/sanitizer/viewer/native-one"
AUTH = {"x-fixture-human": OWNER.user, "sec-fetch-site": "same-origin"}
CSRF = {"origin": ORIGIN, "x-sanitizer-csrf": "owner-fixture"}
PAGE = ("target-a", "frame-a", "document-a", "https://example.invalid/a", "First page")


class Editor:
    owner = OWNER.user

    def __init__(self):
        self.available = True
        self.calls = []

    def __call__(self, operation, **kwargs):
        self.calls.append(operation)
        if not self.available:
            raise ConnectionError("fixture unavailable")
        return {"lists": [], "revision": None}


class ViewerShieldTest(unittest.TestCase):
    def setUp(self):
        self.client = Editor()
        self.app = FastAPI()
        self.viewers = {"native-one": ViewerSelection(
            owner=OWNER.user, browser="browser-a", application="agent-browser",
            session="session-a", profile="profile-a", page_key=PAGE, generation="generation-a",
        )}
        self.captures = []
        self.mount()

    def mount(self):
        mount(self.app, self.client, principal, lambda: None,
              viewer_selection=lambda request, viewer: self.viewers.get(viewer),
              viewer_capture=self.capture)

    def capture(self, selection):
        self.captures.append(selection)
        raise ConnectionError("fixture unavailable")

    def test_owner_context_has_metadata_without_originals(self):
        with TestClient(self.app, base_url=ORIGIN) as http:
            self.assertEqual(http.get(VIEWER + "/editor").status_code, 403)
            self.assertEqual(http.get(VIEWER + "/editor", headers=AUTH | {
                "x-fixture-human": "other",
            }).status_code, 403)
            self.assertEqual(http.get(VIEWER + "/editor", headers=AUTH | {
                "sec-fetch-site": "cross-site",
            }).status_code, 403)
            opened = http.get(VIEWER + "/editor", headers=AUTH, follow_redirects=False)
            self.assertEqual(opened.status_code, 303)
            self.assertEqual(opened.headers["cache-control"], "no-store")
            editor = opened.headers["location"]
            self.assertTrue(editor.startswith(VIEWER + "/"))
            self.assertNotIn(PAGE[-2], editor)
            self.assertEqual(http.get(editor, headers=AUTH).status_code, 200)
            self.assertEqual(http.get(editor).status_code, 403)
            http.cookies.set("sanitizer_csrf", "owner-fixture")
            response = http.post(editor.split("?")[0] + "/observation", headers=AUTH | CSRF, json={})
            self.assertEqual(response.status_code, 200)
            self.assertEqual(response.json(), {
                "context": "browser", "profile_id": "profile-a",
                "page": {"url": PAGE[-2], "title": "First page"},
            })
            self.assertEqual(self.captures, [])

    def test_refresh_uses_exact_live_binding_and_old_context_cannot_act(self):
        with TestClient(self.app, base_url=ORIGIN) as http:
            http.cookies.set("sanitizer_csrf", "owner-fixture")

            def open_context(kind):
                reply = http.get(VIEWER + "/" + kind, headers=AUTH, follow_redirects=False)
                self.assertEqual(reply.status_code, 303)
                return reply.headers["location"].split("?")[0]

            for changes in (
                {"browser": "browser-b", "session": "session-b", "profile": "profile-b"},
                {"page_key": ("target-b", "frame-b", "document-a", PAGE[-2], PAGE[-1])},
                {"page_key": ("target-b", "frame-b", "document-a",
                              "https://example.invalid/a#section", "First page")},
                {"page_key": ("target-b", "frame-b", "document-b",
                              "https://example.invalid/a#section", "First page")},
                {"generation": "generation-b"},
            ):
                with self.subTest(changes=changes):
                    editor, compare_url = open_context("editor"), open_context("compare")
                    self.viewers["native-one"] = replace(self.viewers["native-one"], **changes)
                    before = list(self.client.calls)
                    self.assertEqual(http.get(editor, headers=AUTH).status_code, 403)
                    self.assertEqual(http.post(editor + "/observation", headers=AUTH | CSRF,
                                               json={}).status_code, 403)
                    self.assertEqual(http.post(editor + "/configure", headers=AUTH | CSRF,
                                               json={"setting": "enabled", "value": False}).status_code, 403)
                    self.assertEqual(http.get(compare_url, headers=AUTH).status_code, 403)
                    self.assertEqual(self.client.calls, before)
                    self.assertNotEqual(editor, open_context("editor"))

            old_editor = open_context("editor")
            self.viewers["native-two"] = self.viewers.pop("native-one")
            self.assertEqual(http.get(old_editor, headers=AUTH).status_code, 403)
            self.assertEqual(http.get(VIEWER + "/editor", headers=AUTH).status_code, 403)
            new_viewer = VIEWER.replace("native-one", "native-two")
            transplanted = old_editor.replace("native-one", "native-two")
            self.assertEqual(http.get(transplanted, headers=AUTH).status_code, 403)
            self.assertEqual(http.get(new_viewer + "/editor", headers=AUTH).status_code, 200)
            self.viewers["native-two"] = replace(self.viewers["native-two"], application="other-app")
            self.assertEqual(http.get(new_viewer + "/editor", headers=AUTH).status_code, 403)
            self.viewers["native-two"] = replace(self.viewers["native-two"],
                                                  owner="other", application="agent-browser")
            self.assertEqual(http.get(new_viewer + "/editor", headers=AUTH).status_code, 403)
        self.assertEqual(self.captures, [])

    def test_comparison_discards_private_result_after_view_changes(self):
        binding = self.viewers["native-one"]

        def capture(selected):
            self.assertEqual(selected, binding)
            self.viewers["native-one"] = replace(selected, generation="changed-during-capture")
            return {"private": "discard before rendering"}

        app = FastAPI()
        mount(app, self.client, principal, lambda: None,
              viewer_selection=lambda request, viewer: self.viewers.get(viewer),
              viewer_capture=capture)
        with TestClient(app, base_url=ORIGIN) as http:
            response = http.get(VIEWER + "/compare", headers=AUTH)
            self.assertEqual(response.status_code, 403)
            self.assertNotIn("discard before rendering", response.text)

    def test_shell_is_preserved_for_missing_or_unrecognized_binding(self):
        shell = ('<header><button id="settings"></button></header>'
                 '<aside id="settings-panel" hidden></aside>'
                 '<main id="desktop-viewport"><div id="desktop-surface"></div></main>')
        self.assertEqual(viewer_tools(shell), shell)
        self.assertEqual(viewer_tools(shell, '<invalid>'), shell)
        self.assertEqual(viewer_tools('<main>desktop</main>', 'native-one'), '<main>desktop</main>')
        decorated = viewer_tools(shell, "native-one")
        self.assertIn('<main id="desktop-viewport"><div id="desktop-surface"></div></main>', decorated)
        self.assertIn('href="' + VIEWER + '/editor"', decorated)
        self.assertIn('href="' + VIEWER + '/compare"', decorated)

    def test_switch_during_editor_request_refuses_before_shared_service(self):
        old = self.viewers["native-one"]
        new = replace(old, generation="changed-during-request")
        records = iter((old, old, new))

        def current(request, viewer):
            return next(records)

        app = FastAPI()
        mount(app, self.client, principal, lambda: None,
              viewer_selection=current, viewer_capture=self.capture)
        with TestClient(app, base_url=ORIGIN) as http:
            opened = http.get(VIEWER + "/editor", headers=AUTH, follow_redirects=False)
            self.assertEqual(opened.status_code, 303)
            editor = opened.headers["location"].split("?")[0]
            http.cookies.set("sanitizer_csrf", "owner-fixture")
            response = http.post(editor + "/configure", headers=AUTH | CSRF,
                                 json={"setting": "enabled", "value": False})
            self.assertIn(response.status_code, (403, 409))
        self.assertEqual(self.client.calls, [])


@unittest.skipUnless(os.environ.get("P318_VIEWER_SHELL"), "Native viewer shell not supplied")
class NativeViewerBrowserTest(unittest.TestCase):
    def test_existing_toolbar_switch_navigation_reconnect_and_outage(self):
        with bound_page() as (on_page, session, observed, broker), TemporaryDirectory() as directory:
            production = Broker(Path(directory) / "production", lambda: (10, 11))
            self.addCleanup(production.db.close)
            _, owner = editor_app(Management(broker, production, bytes(32)), OWNER)
            available = True

            def client(operation, **args):
                if not available:
                    raise ConnectionError("Synthetic outage")
                return owner(operation, **args)

            client.owner = OWNER.user
            first = ViewerSelection(
                owner=OWNER.user, browser="browser-a", application="agent-browser",
                session="session", profile="demo", page_key=on_page(page_key, observed),
                generation="generation-a",
            )
            self.assertEqual(first.page_key[-2:], ("https://example.invalid/demo", "Demo"))
            bindings = {"native-one": first}
            app = FastAPI()
            mount(app, client, principal, lambda: on_page(compare, session, client),
                  viewer_selection=lambda request, viewer: bindings.get(viewer),
                  viewer_capture=lambda selected: on_page(compare, session, client, selected))
            shell = Path(os.environ["P318_VIEWER_SHELL"]).read_text()
            css = os.environ.get("P319_VIEWER_CSS")
            if css:
                shell = "<style>" + Path(css).read_text() + "</style>" + shell
            shells = {path: viewer_tools(shell, viewer_id) for path, viewer_id in (
                ("/viewer", "native-one"), ("/reconnected", "native-two"),
            )}
            with (TestClient(app, base_url=ORIGIN) as http,
                  operator_ingress(http, shells, directory) as origin,
                  sync_playwright() as driver):
                browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
                try:
                    context = browser.new_context(ignore_https_errors=True, viewport={"width": 1200, "height": 720})
                    self.assertEqual(context.request.get(origin + "/viewer").status, 403)
                    context.add_cookies([
                        {"name": "fixture_operator", "value": "synthetic-human-session",
                         "url": origin, "secure": True},
                        {"name": "sanitizer_csrf", "value": "viewer-fixture-csrf",
                         "url": origin, "secure": True},
                    ])
                    viewer = context.new_page()
                    viewer.goto(origin + "/viewer")
                    shield = viewer.get_by_role("link", name="Sanitizer", exact=True)

                    def open_editor(label):
                        expect(shield).to_be_visible()
                        with viewer.expect_popup() as popup:
                            shield.click()
                        editor = popup.value
                        expect(editor.locator("[data-panel-context]")).to_have_text(label)
                        expect(viewer.locator("#desktop-surface")).to_be_visible()
                        return editor

                    original = open_editor("Demo · https://example.invalid/demo")
                    on_page(observed.evaluate, "() => history.pushState({}, '', '/demo#second')")
                    bindings["native-one"] = replace(first, page_key=on_page(page_key, observed))
                    with original.expect_response(lambda reply: reply.url.endswith("/editor/read")) as read:
                        original.evaluate(
                            """() => fetch(location.pathname + '/read', {
                                method: 'POST', headers: {'x-sanitizer-csrf': 'viewer-fixture-csrf'},
                                body: '{}'
                            })""")
                    self.assertEqual(read.value.status, 403)
                    navigated = open_editor("Demo · https://example.invalid/demo#second")
                    self.assertNotEqual(original.url, navigated.url)
                    original.close()

                    def second_page():
                        page = observed.context.new_page()
                        page.route("https://example.invalid/second", lambda route: route.fulfill(
                            content_type="text/html",
                            body="<title>Second browser task</title><button>MarkerABC</button>",
                        ))
                        page.goto("https://example.invalid/second")
                        return page

                    alternative = on_page(second_page)
                    next_binding = replace(first, page_key=on_page(page_key, alternative),
                                           browser="browser-b", session="session-b", profile="profile-b",
                                           generation="generation-b")
                    bindings["native-one"] = next_binding
                    viewer.set_viewport_size({"width": 390, "height": 740})
                    switched = open_editor("Second browser task · https://example.invalid/second")
                    expect(switched.get_by_label("Simulated browser profile ID")).to_have_value("profile-b")
                    self.assertNotEqual(navigated.url, switched.url)
                    navigated.close()

                    bindings["native-two"] = replace(bindings.pop("native-one"), generation="generation-c")
                    with viewer.expect_popup() as popup:
                        shield.click()
                    self.assertIn("viewer_selection_unavailable", popup.value.locator("body").inner_text())
                    popup.value.close()
                    viewer.goto(origin + "/reconnected")
                    reconnected = open_editor("Second browser task · https://example.invalid/second")
                    self.assertNotEqual(switched.url, reconnected.url)
                    switched.close()

                    on_page(session.configure, Policy(False))
                    self.assertFalse(session.enabled)
                    disabled = open_editor("Second browser task · https://example.invalid/second")
                    disabled.close()
                    self.assertEqual(on_page(alternative.locator("button").inner_text), "MarkerABC")
                    available = False
                    with viewer.expect_popup() as popup:
                        shield.click()
                    unavailable = popup.value
                    expect(unavailable.locator("#sanitizer-message")).to_contain_text("Shared editor refused")
                    expect(viewer.locator("#desktop-surface")).to_be_visible()
                    self.assertEqual(on_page(alternative.locator("button").inner_text), "MarkerABC")
                finally:
                    browser.close()
