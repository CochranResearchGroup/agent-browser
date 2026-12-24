"""Exercise the public command boundary with an isolated browser."""
import unittest
from playwright.sync_api import sync_playwright
from gateway import Policy, Runtime, Session


class GatewayTest(unittest.TestCase):
    def test_protected_admission_requires_explicit_isolation(self):
        with self.assertRaisesRegex(ValueError, "fresh isolated session required"):
            Session("test", None, policy=Policy(True))
        session = Session("test", lambda argv: "ordinary")
        with self.assertRaisesRegex(ValueError, "fresh isolated session required"):
            session.configure(Policy(True))
        self.assertEqual(session.command(["snapshot"]), {"result": "ordinary"})

    def test_operator_can_switch_without_losing_tab(self):
        with sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
            try:
                page = browser.new_page()
                page.set_content("<title>Synthetic</title>")
                def ordinary(argv):
                    self.assertEqual(argv[0], "eval")
                    return page.evaluate(argv[1])

                session = Session("test", ordinary, runtime=Runtime(isolated=lambda: True))
                read = ["eval", "document.title"]
                self.assertEqual(session.command(read), {"result": "Synthetic"})
                session.configure(Policy(True))
                self.assertEqual(session.command(["sanitizer", "status"]), {
                    "result": {
                        "enabled": True, "inherited": True, "connected": False,
                        "protection": "Unavailable · Blocked",
                    }
                })
                for argv in (read, ["snapshot"], ["screenshot"], ["--cdp", "9222"],
                             ["service", "request"], ["mcp"], ["batch"], ["get", "html"]):
                    self.assertEqual(session.command(argv), {"refused": True})
                session.configure(Policy(True, {"test": False}))
                self.assertEqual(session.command(read), {"result": "Synthetic"})
                session.configure(Policy(False, {"test": True}))
                self.assertEqual(session.command(read), {"refused": True})
            finally:
                browser.close()
