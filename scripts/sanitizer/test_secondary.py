import json
import unittest

from test_protected import fixture


class SecondaryTest(unittest.TestCase):
    def test_metadata_and_history(self):
        with fixture() as (session, page, broker):
            host = session.host
            host.authorize = lambda url, title: url.startswith("https://example.invalid/")
            page.goto("https://example.invalid/MarkerABC")
            page.evaluate("document.title='MarkerABC'")
            run = session.command
            self.assertEqual(run(["get", "title"]), {"result": "Customer"})
            self.assertEqual(run(["get", "url"]), {"result": "https://example.invalid/Customer"})
            for args in (["console"], ["errors"], ["network", "requests"], ["download", "@e1"],
                         ["trace", "start"], ["cookies"], ["history"], ["storage", "local"],
                         ["screenshot", "raw.png"], ["service", "diagnostics"], ["state", "save"],
                         ["eval", "throw new Error('MarkerABC')"], ["auth", "show"], ["pdf"]):
                self.assertEqual(run(args), {"refused": True})
            page.evaluate("console.log('MarkerABC')")
            self.assertNotIn("MarkerABC", json.dumps(run(["sanitizer", "status"])))
            self.assertFalse(broker.pending)
            self.assertFalse(host.refs)
            def fail(*args):
                raise RuntimeError("MarkerABC")
            host.authorize = fail
            self.assertEqual(run(["get", "title"]), {"refused": True})
