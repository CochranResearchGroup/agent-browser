"""Synthetic authenticated native viewer shell and shared editor."""
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from fastapi import FastAPI
from fastapi.testclient import TestClient
from sanitizer.delivery import Broker, Refused
from sanitizer.management import Management
from test_protected import fixture
from test_dashboard_editor import OWNER, ORIGIN, editor_app, principal
from handoff import compare, mount, viewer_tools


class HandoffTest(unittest.TestCase):
    def test_owner_only_same_input_comparisons_and_resume(self):
        with fixture() as (session, page, broker), TemporaryDirectory() as tmp:
            alternate = Broker(Path(tmp) / "unused", lambda: (10, 11))
            self.addCleanup(alternate.db.close)
            management = Management(broker, alternate, bytes(32))
            _, owner = editor_app(management, OWNER)
            owner("save", revision=None, lists=[
                {"name":"Synthetic","rules": [{"search": "MarkerABC", "replace": "Draft"}]}])
            page.locator("button").evaluate("(b)=>b.style.font='bold 44px Arial'")
            output = compare(session.host, owner)
            self.assertEqual(output["dom"]["original"], "MarkerABC")
            self.assertEqual(output["dom"]["active"], "Customer")
            self.assertEqual(output["dom"]["draft"], "Draft")
            self.assertIn("Draft", str(output["snapshot"]["draft"]))
            self.assertTrue(output["image"]["original"])
            self.assertIn("jpeg", output["image"]["active"])
            self.assertIn("jpeg", output["image"]["draft"])
            self.assertIsNone(session.host.last_delivery)
            self.assertTrue(output["dom"]["matches"])
            self.assertGreaterEqual(output["elapsedUpperMs"], 0)
            self.assertEqual(session.command(["compare"]), {"refused": True})
            shell = '<header><div id="settings-panel"></div></header>'
            if "P318_VIEWER_SHELL" in os.environ:
                shell = Path(os.environ["P318_VIEWER_SHELL"]).read_text()
            self.assertIn('href="/sanitizer/compare"', viewer_tools(shell))
            self.assertIn('href="/editor"', viewer_tools(shell))
            app = FastAPI()
            calls = []
            def capture():
                calls.append(1)
                return output
            mount(app, owner, principal, capture)
            with TestClient(app, base_url=ORIGIN) as http:
                self.assertEqual(http.get("/sanitizer/compare").status_code, 403)
                self.assertEqual(http.get("/sanitizer/compare", headers={"x-fixture-human":"other"}).status_code, 403)
                self.assertEqual(calls, [])
                headers = {"x-fixture-human": OWNER.user, "sec-fetch-site":"same-origin"}
                self.assertEqual(http.get("/editor", headers=headers).status_code, 200)
                result = http.get("/sanitizer/compare", headers=headers)
                self.assertEqual(result.status_code, 200)
                self.assertEqual(result.headers["cache-control"], "no-store")
                self.assertIn("Draft", result.text)
                self.assertEqual(calls, [1])
            button = next(r for r in session.command(["snapshot"])["result"] if r["role"] == "button")
            self.assertIn("result", session.command(["click", button["ref"]]))
            self.assertEqual(page.evaluate("window.calls"), 1)
