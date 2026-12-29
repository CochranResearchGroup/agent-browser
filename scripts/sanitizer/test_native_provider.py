"""Exercise the private Native gateway without an operator account or a desktop."""
from dataclasses import replace
import secrets
import unittest

from fastapi.testclient import TestClient

from handoff import ViewerSelection
from native_provider import NativeLease, native_provider
from test_viewer_shield import Editor, PAGE


class NativeProviderTests(unittest.TestCase):
    def setUp(self):
        self.editor = Editor()
        self.origin = "https://viewer.invalid"
        self.viewer = "a" * 32
        self.path = "/sanitizer/viewer/" + self.viewer + "/editor"
        token = secrets.token_hex(32)
        self.headers = {
            "authorization": "Bearer " + token, "sec-fetch-site": "same-origin",
            "x-remote-view-origin": self.origin, "x-remote-view-operator": self.editor.owner,
            "x-remote-view-slot": "1", "x-remote-view-generation": "2",
            "x-remote-view-handoff": "opaque",
        }
        self.current = ViewerSelection(self.editor.owner, "browser", "agent-browser",
                                       "session", "profile", PAGE, "epoch-1")
        self.lease = NativeLease("opaque", 1, 2, self.viewer, self.current)
        app = native_provider(self, self.editor, origin=self.origin, token=token,
                              current_lease=lambda viewer_id: self.lease)
        self.http = TestClient(app, base_url=self.origin, headers=dict(self.headers))
        self.addCleanup(self.http.close)

    def dispatch(self, fn):
        return fn(self)

    def selection(self, epoch):
        return replace(self.current, generation=epoch)

    def test_requires_gateway_and_exact_current_binding(self):
        for key in self.headers:
            with self.subTest(key=key):
                self.assertEqual(self.http.get(self.path, headers={key: "wrong"}).status_code, 403)
        self.assertEqual(self.http.get(self.path.replace(self.viewer, "b" * 32)).status_code, 403)
        for field in ("session", "profile", "owner", "browser", "application", "page_key"):
            before = self.current
            self.current = replace(before, **{field: "other"})
            self.assertEqual(self.http.get(self.path).status_code, 403)
            self.current = before
        self.assertEqual(self.editor.calls, [])

    def test_context_and_csrf_expire_across_selection_changes(self):
        opened = self.http.get(self.path)
        self.assertEqual(opened.status_code, 200)
        url = opened.url.path
        token = self.http.cookies["sanitizer_csrf"]
        headers = {"origin": self.origin, "x-sanitizer-csrf": token}
        self.assertEqual(self.http.post(url + "/read", json={}, headers=headers).status_code, 200)
        self.assertEqual(self.http.post(url + "/read", json={}, headers=headers | {
            "cookie": "sanitizer_csrf=other", "x-sanitizer-csrf": "other",
        }).status_code, 403)
        self.lease = replace(self.lease, selected=replace(self.current, generation="returned"))
        self.assertEqual(self.http.get(url).status_code, 403)
        self.assertEqual(self.http.post(url + "/read", json={}, headers=headers).status_code, 403)
        self.assertNotEqual(self.http.get(self.path).url.path, url)
        self.lease = None
        self.assertEqual(self.http.get(self.path).status_code, 403)
        self.assertEqual(self.editor.calls, ["read"])
