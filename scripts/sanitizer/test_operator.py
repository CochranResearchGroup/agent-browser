"""Operator status must be scoped to all three trusted identifiers."""
import unittest
from gateway import Policy, Runtime, Session
from operator_status import OperatorSetup, OperatorStatus
from setup import SetupDiagnostics


class OperatorTest(unittest.TestCase):
    def test_setup_diagnostics_requires_the_authenticated_owner_without_a_selection(self):
        setup = OperatorSetup("owner", SetupDiagnostics(), integration_enabled=lambda: False)
        request = {"owner": "owner", "action": "setup"}
        diagnostics = setup.command(request)["result"]
        self.assertIs(diagnostics["integrationEnabled"], False)
        self.assertEqual(diagnostics["installation"], "unconfigured")
        for query in ({"action": "setup"}, request | {"owner": "other"},
                      request | {"tabId": "unbound"}, request | {"action": "activate"}):
            self.assertEqual(setup.command(query), {"refused": True})

        session = Session("fixture", None, runtime=Runtime(isolated=lambda: True))
        projection = OperatorStatus("owner", "browser", "tab", session, setup=setup)
        self.assertEqual(projection.command(request)["result"], diagnostics)
        with self.assertRaises(ValueError):
            OperatorStatus("other", "browser", "tab", session, setup=setup)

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
