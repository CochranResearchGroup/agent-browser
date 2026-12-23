"""Operator status must be scoped to all three trusted identifiers."""
import unittest
from gateway import Session, Policy
from operator_status import OperatorStatus


class OperatorTest(unittest.TestCase):
    def test_bound_status(self):
        session = Session("fixture", None, policy=Policy(True))
        projection = OperatorStatus("owner", "browser", "tab", session)
        query = dict(owner="owner", browserId="browser", tabId="tab")
        self.assertEqual(projection.command(query)["result"], dict(
            enabled=True, connected=False, protection="Unavailable · Blocked", lastDelivery=None))
        for field in (*query, "extra"):
            self.assertEqual(projection.command(query | {field: "other"}), {"refused": True})
        session.configure(Policy(False))
        self.assertEqual(projection.command(query)["result"], dict(
            enabled=False, connected=False, protection=None, lastDelivery=None))
