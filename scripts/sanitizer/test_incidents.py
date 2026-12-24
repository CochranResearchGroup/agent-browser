"""Exercise outage recovery and containment on the real protected browser path."""

import json
from pathlib import Path
import unittest
from unittest.mock import patch

from sanitizer.delivery import BLOCKED, OFF, ON, PASS, Identity, Refused

from gateway import Policy, Session
from incidents import IncidentRuntime
from protected import BrowserHost
from test_protected import fixture

REFUSED = {"refused": True}


def button(session):
    response = session.command(["snapshot"])
    return next(row for row in response["result"] if row["role"] == "button")


class IncidentTest(unittest.TestCase):
    def test_owner_modes_and_outage_recovery_do_not_replay_actions(self):
        available = True
        with fixture(processing_available=lambda: available) as (session, page, broker):
            self.assertEqual(button(session)["name"], "Customer")
            protected_delivery = session.command(["sanitizer", "status"])["result"]["lastDelivery"]
            broker._configure("demo", {"enabled": False})
            status = session.command(["sanitizer", "status"])["result"]
            self.assertEqual((status["protection"], status["lastDelivery"]),
                             (OFF, protected_delivery))
            self.assertEqual(button(session)["name"], "MarkerABC")

            broker._configure("demo", {"enabled": True})
            available = False
            status = session.command(["sanitizer", "status"])["result"]
            self.assertEqual((status["protection"], status["connected"]), (BLOCKED, True))
            self.assertEqual(session.command(["snapshot"]), REFUSED)
            self.assertEqual(session.command(["sanitizer", "configure", "pass_on_outage"]), REFUSED)
            broker._configure("demo", {"pass_on_outage": True})
            status = session.command(["sanitizer", "status"])["result"]
            self.assertEqual((status["protection"], status["lastDelivery"]),
                             (PASS, protected_delivery))
            self.assertEqual(button(session)["name"], "MarkerABC")

            broker.activate("demo", [{"rules": [{"search": "MarkerABC", "action": "withhold"}]}])
            self.assertEqual(session.command(["snapshot"]), REFUSED)
            broker.activate("demo", [{"rules": [{"search": "MarkerABC", "replace": "Customer"}]}])
            click = ["click", button(session)["ref"]]
            endpoint = Path(session.host.endpoint)
            offline = endpoint.with_name("offline")
            dispatch = session.host.dispatch

            def lose_reply(argv):
                self.assertEqual(dispatch(argv), {"clicked": True})
                endpoint.rename(offline)
                raise OSError("synthetic reply loss")

            try:
                with patch.object(session.host, "dispatch", lose_reply):
                    self.assertEqual(session.command(click), REFUSED)
                status = session.command(["sanitizer", "status"])["result"]
                self.assertEqual((status["connected"], status["protection"]), (False, BLOCKED))
                self.assertEqual(status["lastDelivery"], protected_delivery)
                self.assertEqual(session.command(["snapshot"]), REFUSED)
                self.assertEqual(page.evaluate("window.calls"), 1)
            finally:
                if offline.exists():
                    offline.rename(endpoint)

            available = True
            self.assertEqual(session.command(click), REFUSED)
            self.assertEqual(button(session)["name"], "Customer")
            self.assertEqual(session.command(["sanitizer", "status"])["result"]["protection"], ON)
            self.assertEqual(page.evaluate("window.calls"), 1)

    def test_containment_revokes_runtime_grants_and_requires_fresh_recovery(self):
        with fixture() as (seed, page, broker):
            runtime = IncidentRuntime(Policy(True), isolated=lambda: True)
            host = seed.host
            session = runtime.open_session("demo", None, host=host)
            shared_host = BrowserHost(
                broker, Identity("host", "demo", "agent-browser", "shared"), page,
                host.endpoint, host.authorize,
            )
            shared = Session("demo", None, host=shared_host, runtime=runtime)
            original_ref = button(session)["ref"]
            self.assertEqual(button(shared)["name"], "Customer")
            pending = broker.capture(host.identity, "MarkerABC")
            notices = []
            broker.notify = notices.append

            receipts = runtime.contain()
            self.assertEqual(runtime.contain(), ())
            self.assertEqual({r["session"] for r in notices}, {"session", "shared"})
            self.assertEqual(len(notices), 2)
            self.assertEqual({r["id"] for r in notices}, set(receipts))
            for notice in notices:
                self.assertEqual(set(notice), {"id", "session", "confirmed"})
                self.assertEqual(broker.incident(notice["id"]), notice)
            self.assertNotIn("MarkerABC", json.dumps(notices))
            self.assertFalse(broker.pending)
            self.assertFalse(broker.grants)
            with self.assertRaises(Refused):
                broker.redeem(host.agent, pending)
            self.assertEqual(session.command(["snapshot"]), REFUSED)
            self.assertEqual(shared.command(["snapshot"]), REFUSED)
            with self.assertRaises(ValueError):
                session.configure(Policy(False))
            with self.assertRaises(ValueError):
                runtime.open_session("demo", None, host=host)
            for receipt in receipts:
                broker.confirm(receipt)
            with self.assertRaises(Refused):
                broker.grant(host.agent)

            clean_page = page.context.browser.new_page()
            try:
                clean_page.route("https://example.invalid/**", lambda route: route.fulfill(
                    content_type="text/html", body="<title>Demo</title><button>MarkerABC</button>",
                ))
                clean_page.goto("https://example.invalid/demo")
                clean_host = BrowserHost(
                    broker, Identity("host", "demo", "agent-browser", "fresh"),
                    clean_page, host.endpoint, host.authorize,
                )
                clean_runtime = IncidentRuntime(Policy(True), isolated=lambda: True)
                clean = clean_runtime.open_session("demo", None, host=clean_host)
                self.assertEqual(clean.command(["click", original_ref]), REFUSED)
                self.assertEqual(button(clean)["name"], "Customer")
                self.assertEqual(session.command(["snapshot"]), REFUSED)
            finally:
                clean_page.context.close()

    def test_service_notice_fences_a_result_before_publication(self):
        with fixture() as (seed, _, broker):
            runtime = IncidentRuntime(Policy(True), isolated=lambda: True)
            session = runtime.open_session("demo", None, host=seed.host)
            broker.notify = lambda notice: runtime.on_exposure(broker, notice)
            dispatch = seed.host.dispatch

            def expose_after_capture(argv):
                response = dispatch(argv)
                broker.expose(seed.host.identity.session)
                return response

            with patch.object(seed.host, "dispatch", expose_after_capture):
                self.assertEqual(session.command(["snapshot"]), REFUSED)
            self.assertEqual(session.command(["snapshot"]), REFUSED)
            with self.assertRaises(ValueError):
                session.configure(Policy(False))
