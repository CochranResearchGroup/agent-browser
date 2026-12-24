"""Operator status must be scoped to all three trusted identifiers."""
import unittest
from gateway import Policy, Runtime, Session
from operator_status import OperatorStatus


class OperatorTest(unittest.TestCase):
    def test_bound_status(self):
        session = Session("fixture", None, runtime=Runtime(Policy(True), isolated=lambda: True))
        editor_url = "https://sanitizer-editor.test/editor"
        projection = OperatorStatus("owner", "browser", "tab", session, editor_url=editor_url)
        query = dict(owner="owner", browserId="browser", tabId="tab")
        self.assertEqual(projection.command(query)["result"], dict(
            enabled=True, connected=False, protection="Unavailable · Blocked", lastDelivery=None, editorUrl=editor_url))
        self.assertNotIn("editorUrl", session.command(["sanitizer", "status"])["result"])
        for field in (*query, "editorUrl", "extra"):
            self.assertEqual(projection.command(query | {field: "other"}), {"refused": True})
        session.configure(Policy(False))
        self.assertEqual(projection.command(query)["result"], dict(
            enabled=False, connected=False, protection=None, lastDelivery=None, editorUrl=editor_url))
