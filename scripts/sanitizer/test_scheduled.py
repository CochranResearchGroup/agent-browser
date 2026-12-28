"""Policy boundaries exercised through the native scheduler's supervisor protocol."""
import tempfile
import unittest
from pathlib import Path

from delegation import Binding
from gateway import Runtime, Session
from scheduled import ScheduledWork
from overrides import OverrideChange
from settings import SettingsChange, SettingsStore


class ScheduledTests(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(tempfile.TemporaryDirectory())
        self.now = (100, 101)
        self.settings = SettingsStore(Path(directory) / "settings.db", "operator",
                                      clock=lambda: self.now)
        self.binding = Binding("operator", "agent", "task", "session", "profile")
        self.calls = []
        self.admitted = True
        self.host = ProtectedHost(self.calls)
        self.session = Session("profile", self.ordinary, host=self.host,
                               runtime=Runtime(settings=self.settings, isolated=lambda: True))
        self.work = ScheduledWork(self.session, self.binding, authorize=lambda _: self.admitted)

    def ordinary(self, argv):
        self.calls.append(("ordinary", argv))
        return "synthetic-private"

    def request(self, operation, **fields):
        if operation == "schedule":
            fields.setdefault("session", self.binding.session)
        return self.work.dispatch({"operation": operation, **fields}, lambda value: value)

    def schedule(self):
        return self.request("schedule", argv=["get", "title"])["result"]["ticket"]

    def change(self, value):
        self.settings.change(SettingsChange("global", value), source="cli")

    def test_schedule_does_not_pin_mode_and_policy_change_withholds_retained_result(self):
        ticket = self.schedule()
        self.assertEqual(self.calls, [])
        self.change("on")
        self.assertEqual(self.request("execute", ticket=ticket), {"result": True})
        self.assertEqual(self.calls, [("protected", ["get", "title"])])
        self.assertEqual(self.request("retrieve", ticket=ticket), {"result": "masked"})
        self.change("off")
        self.assertEqual(self.request("retrieve", ticket=ticket), {"refused": True})
        self.assertEqual(self.request("execute", ticket=ticket), {"refused": True})
        self.assertEqual(len(self.calls), 1)


    def test_override_expiry_is_checked_at_dispatch_and_each_retrieval(self):
        self.change("on")
        self.assertTrue(self.settings.activate_override(
            "a" * 32, self.binding, OverrideChange(False), lambda: (100, 120),
            decision=self.settings.decision(),
        ))
        ordinary = self.schedule()
        protected = self.schedule()
        self.assertEqual(self.request("execute", ticket=ordinary), {"result": True})
        self.assertEqual(self.request("retrieve", ticket=ordinary), {"result": "synthetic-private"})

        self.now = (119, 120)
        self.assertEqual(self.request("retrieve", ticket=ordinary), {"refused": True})
        self.assertEqual(self.request("execute", ticket=protected), {"result": True})
        self.assertEqual(self.request("retrieve", ticket=protected), {"result": "masked"})
        self.assertEqual(self.calls, [("ordinary", ["get", "title"]),
                                      ("protected", ["get", "title"])])
        self.assertEqual(self.settings.override_audit()[0]["outcome"], "expired")

    def test_revocation_and_wrong_ticket_do_not_dispatch_or_replay(self):
        valid = self.schedule()
        self.assertEqual(self.request("schedule", argv=["get", "title"], session="other"),
                         {"refused": True})
        self.assertEqual(self.request("execute", ticket="0" * 32), {"refused": True})
        self.admitted = False
        self.assertEqual(self.request("schedule", argv=["get", "title"]), {"refused": True})
        self.assertEqual(self.request("execute", ticket=valid), {"refused": True})
        self.admitted = True
        self.assertEqual(self.request("execute", ticket=valid), {"refused": True})
        self.assertEqual(self.request("retrieve", ticket=valid), {"refused": True})
        self.assertEqual(self.calls, [])

    def test_policy_change_during_execution_withholds_and_burns_the_effect(self):
        def ordinary(argv):
            self.calls.append(("ordinary", argv))
            self.change("on")
            return {"clicked": True}

        self.session.ordinary = ordinary
        ticket = self.request("schedule", argv=["click", "@e17"])["result"]["ticket"]
        self.assertEqual(self.request("execute", ticket=ticket), {"refused": True})
        self.assertEqual(self.request("execute", ticket=ticket), {"refused": True})
        self.assertEqual(self.request("retrieve", ticket=ticket), {"refused": True})
        self.assertEqual(self.calls, [("ordinary", ["click", "@e17"])])

    def test_processor_rule_change_withholds_staged_results(self):
        self.change("on")
        ticket = self.schedule()
        self.assertEqual(self.request("execute", ticket=ticket), {"result": True})
        self.host.activation = 1
        self.assertEqual(self.request("retrieve", ticket=ticket), {"refused": True})
        self.assertEqual(self.calls, [("protected", ["get", "title"])])


class ProtectedHost:
    def __init__(self, calls):
        self.calls = calls
        self.activation = 0

    def connected(self):
        return True

    def dispatch(self, argv):
        self.calls.append(("protected", argv))
        return "masked"

    def retain_delivery(self, response, retain):
        return retain(response, self.activation)

    def publish_retained(self, activation, response, deliver):
        if activation != self.activation:
            return deliver({"refused": True})
        return deliver(response)
