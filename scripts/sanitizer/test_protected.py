"""Synthetic host backed by real Chromium and the real restricted Unix client."""
import json
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from playwright.sync_api import sync_playwright
from sanitizer.delivery import Broker, Identity
from sanitizer.transport import serve

from gateway import Policy, Runtime, Session
from protected import BrowserHost


@contextmanager
def fixture(*, clock=lambda: (10, 11), runtime=None, transport=serve, retained=None, reopen=False, **options):
    with TemporaryDirectory() as directory, sync_playwright() as driver:
        root = Path(directory)
        broker = Broker(root / "broker", clock, **options)
        broker.activate("demo", [{"rules": [{"search": "MarkerABC", "replace": "Customer"}]}])
        if reopen:
            broker.db.close()
            broker = Broker(root / "broker", clock, **options)
        browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
        try:
            page = browser.new_context().new_page()
            page.route("https://example.invalid/**", lambda route: route.fulfill(
                content_type="text/html", body="""<title>Demo</title>
                <button onclick="window.calls=(window.calls||0)+1">MarkerABC</button>"""))
            page.goto("https://example.invalid/demo")
            endpoint = str(root / "redeem")
            with transport(broker, endpoint):
                host = BrowserHost(broker, Identity("host", "demo", "agent-browser", "session"),
                                   page, endpoint, lambda url, title:
                                   url == "https://example.invalid/demo" and title == "Demo")
                if runtime is None:
                    runtime = Runtime(Policy(True), isolated=lambda: True)
                yield Session("demo", None, host=host, runtime=runtime, retained=retained), page, broker
        finally:
            browser.close()
            broker.db.close()


class ProtectedTest(unittest.TestCase):
    def test_reopened_rule_store_protects_the_first_observation(self):
        with fixture(reopen=True) as (session, _, _):
            result = session.command(["snapshot"])
            self.assertIn("result", result)
            rows = result["result"]
            self.assertEqual(next(row["name"] for row in rows if row["role"] == "button"),
                             "Customer")

    def test_reference_is_bound_to_the_admission_that_received_it(self):
        runtime = Runtime(Policy(True), isolated=lambda: True)
        with fixture(runtime=runtime) as (first, page, _):
            peer = Session("demo", None, host=first.host, runtime=runtime)
            rows = first.command(["snapshot"])["result"]
            issued = next(row["ref"] for row in rows if row["role"] == "button")
            self.assertEqual(peer.command(["click", issued]), {"refused": True})
            self.assertIsNone(page.evaluate("window.calls"))

    def test_snapshot_click_and_fencing(self):
        with fixture() as (session, page, broker):
            self.assertIsNone(session.command(["sanitizer", "status"])["result"]["lastDelivery"])
            response = session.command(["snapshot"])
            self.assertNotIn("MarkerABC", json.dumps(response))
            button = next(r for r in response["result"] if r["role"] == "button")
            self.assertEqual(button["name"], "Customer")
            self.assertFalse(broker.pending)
            self.assertEqual(session.command(["sanitizer", "status"])["result"]["lastDelivery"], 10.5)
            click = ["click", button["ref"]]
            self.assertIn("result", session.command(click))
            self.assertEqual(session.command(click), {"refused": True})
            self.assertEqual(page.evaluate("window.calls"), 1)
            fresh = session.command(["snapshot"])["result"]
            page.reload()
            stale = next(r["ref"] for r in fresh if r["role"] == "button")
            self.assertEqual(session.command(["click", stale]), {"refused": True})
            self.assertIsNone(page.evaluate("window.calls"))
            page.goto("https://example.invalid/forbidden")
            self.assertEqual(session.command(["snapshot"]), {"refused": True})

    def test_retained_peer_refs_expire_when_runtime_switches_mode(self):
        runtime = Runtime(Policy(True), isolated=lambda: True)
        with fixture(runtime=runtime) as (session, page, _):
            host = session.host
            peer = Session("demo", None, runtime=runtime, host=host)

            def button_ref(run):
                return next(x["ref"] for x in run(["snapshot"])["result"] if x["role"] == "button")

            retained = button_ref(peer.command)
            session.configure(Policy(False))
            session.configure(Policy(True), host)
            self.assertEqual(peer.command(["click", retained]), {"refused": True})
            self.assertIsNone(page.evaluate("window.calls"))
            self.assertIn("result", peer.command(["click", button_ref(peer.command)]))
            self.assertEqual(page.evaluate("window.calls"), 1)

            pending = []
            dispatch = host.dispatch

            def switch_before_delivery(argv):
                result = dispatch(argv)
                pending.append(next(x["ref"] for x in result if x["role"] == "button"))
                session.configure(Policy(False))
                session.configure(Policy(True), host)
                return result

            host.dispatch = switch_before_delivery
            self.assertEqual(peer.command(["snapshot"]), {"refused": True})
            host.dispatch = dispatch
            self.assertEqual(peer.command(["click", pending[0]]), {"refused": True})
            self.assertIn("result", peer.command(["click", button_ref(peer.command)]))
            self.assertEqual(page.evaluate("window.calls"), 2)

    def test_rule_change_before_publication_and_after_snapshot(self):
        with fixture() as (session, page, broker):
            run = session.command
            ref = next(x["ref"] for x in run(["snapshot"])["result"] if x["role"] == "button")
            rules = [{"rules": [{"search": "MarkerABC", "replace": "Another"}]}]
            broker.activate("demo", rules)
            self.assertEqual(run(["click", ref]), {"refused": True})
            self.assertIsNone(page.evaluate("window.calls"))
            dispatch = session.host.dispatch

            def change_before_return(argv):
                result = dispatch(argv)
                broker.activate("demo", rules)
                return result

            session.host.dispatch = change_before_return
            self.assertEqual(run(["snapshot"]), {"refused": True})
