"""Exercise live transitions at the supervisor API and command socket."""
import json
import socket
import tempfile
import threading
import unittest
from pathlib import Path

from playwright.sync_api import sync_playwright

from gateway import Policy, Runtime, Session, serve


class SwitchTest(unittest.TestCase):
    def test_fences_pending_socket_reply(self):
        started = threading.Event()
        release = threading.Event()
        stopping = threading.Event()

        def ordinary(argv):
            started.set()
            if not release.wait(5):
                raise TimeoutError
            return "synthetic pre-transition page data"

        runtime = Runtime(isolated=lambda: True)
        session = Session("test", ordinary, runtime=runtime)
        peer = Session("test", lambda argv: self.fail("overlapping dispatch"), runtime=runtime)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "command"
            server = threading.Thread(target=serve, args=(path, session, stopping))
            server.start()
            try:
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                    client.settimeout(5)
                    for _ in range(100):
                        try:
                            client.connect(str(path))
                            break
                        except (FileNotFoundError, ConnectionRefusedError):
                            stopping.wait(0.01)
                    else:
                        self.fail("command socket never became available")
                    client.sendall(b'["snapshot"]\n')
                    self.assertTrue(started.wait(5))
                    peer.configure(Policy(True))
                    self.assertEqual(peer.command(["snapshot"]), {"refused": True})
                    peer.configure(Policy(False))
                    release.set()
                    with client.makefile("rb") as reply:
                        self.assertEqual(json.loads(reply.readline()), {"refused": True})
            finally:
                release.set()
                stopping.set()
                server.join(6)
                self.assertFalse(server.is_alive())


    def test_shared_agents_keep_two_authenticated_tabs(self):
        with sync_playwright() as driver:
            browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
            try:
                context = browser.new_context()
                context.route("https://example.invalid/**", lambda route: route.fulfill(
                    status=200, content_type="text/html",
                    body=f"<title>{route.request.url.rsplit('/', 1)[1]}</title>"))
                context.add_cookies([dict(
                    name="synthetic-session", value="signed-in", url="https://example.invalid"
                )])
                pages = [context.new_page(), context.new_page()]
                for title, page in zip(("First", "Second"), pages, strict=True):
                    page.goto("https://example.invalid/" + title)

                class Host:
                    def __init__(self, page):
                        self.page = page

                    def connected(self):
                        return True

                    def dispatch(self, argv):
                        if argv == ["snapshot"]:
                            return {"title": self.page.title(), "signedIn": self.page.evaluate(
                                "document.cookie === 'synthetic-session=signed-in'")}

                    def status(self):
                        return dict(protection="protected", lastDelivery=10.5, private="ignored")

                def bind(page):
                    def ordinary(argv):
                        return page.evaluate(argv[1])
                    return ordinary

                first_host, second_host = map(Host, pages)
                protected_permission = False
                runtime = Runtime(isolated=lambda: True)
                first = Session("first", bind(pages[0]), runtime=runtime, host=first_host)
                second = Session("second", bind(pages[1]), runtime=runtime, host=second_host,
                                 authorize=lambda enabled: not enabled or protected_permission)
                self.assertEqual(first.command(["eval", "document.title"]), {"result": "First"})
                self.assertEqual(second.command(["eval", "document.title"]), {"result": "Second"})

                first.configure(Policy(True), first_host)
                self.assertEqual(second.command(["snapshot"]), {"refused": True})
                protected_permission = True
                for title, session in (("First", first), ("Second", second)):
                    self.assertEqual(session.command(["eval", "document.cookie"]), {"refused": True})
                    self.assertEqual(session.command(["snapshot"]), {
                        "result": {"title": title, "signedIn": True}
                    })
                self.assertEqual(second.command(["sanitizer", "status"]), {"result": {
                    "enabled": True, "inherited": True, "connected": True,
                    "lastDelivery": 10.5, "protection": "protected",
                }})
                first.configure(Policy(False))
                for title, session in (("First", first), ("Second", second)):
                    self.assertEqual(session.command(["eval", "document.title"]), {"result": title})
                self.assertEqual(context.pages, pages)
            finally:
                browser.close()

    def test_refuses_conflicting_admissions_and_transitions(self):
        runtime = Runtime(Policy(True, {"ordinary": False}), isolated=lambda: True)
        first = Session("protected", None, runtime=runtime)
        with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
            Session("ordinary", lambda argv: "raw", runtime=runtime)
        with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
            Session("protected", lambda argv: "raw", runtime=runtime, policy=Policy(False))
        second = Session("also-protected", None, runtime=runtime)
        with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
            first.configure(Policy(True, {"also-protected": False}))
        for member in first, second:
            self.assertEqual(member.command(["sanitizer", "status"]), {
                "result": {
                        "enabled": True, "inherited": True, "connected": False,
                        "protection": "Unavailable · Blocked",
                    }
            })

    def test_isolation_loss_requires_fresh_runtime(self):
        isolated = True
        runtime = Runtime(isolated=lambda: isolated)
        original = Session("test", lambda argv: "ordinary", runtime=runtime)
        isolated = False
        with self.assertRaisesRegex(ValueError, "fresh isolated session required"):
            original.configure(Policy(True))
        self.assertEqual(original.command(["snapshot"]), {"refused": True})
        isolated = True
        with self.assertRaisesRegex(ValueError, "fresh isolated session required"):
            Session("test", lambda argv: "ordinary", runtime=runtime)
        fresh = Runtime(isolated=lambda: isolated)
        new = Session("test", lambda argv: "ordinary", runtime=fresh)
        self.assertEqual(new.command(["snapshot"]), {"result": "ordinary"})

    def test_rechecks_permission_before_delivering_pending_result(self):
        permitted = True
        started = threading.Event()
        release = threading.Event()
        result = []

        def ordinary(argv):
            started.set()
            if not release.wait(5):
                raise TimeoutError
            return "synthetic protected page data"

        session = Session("test", ordinary, authorize=lambda enabled: permitted)
        client = threading.Thread(target=lambda: result.append(session.command(["get", "text"])))
        client.start()
        try:
            self.assertTrue(started.wait(5))
            permitted = False
        finally:
            release.set()
            client.join(6)
        self.assertFalse(client.is_alive())
        self.assertEqual(result, [{"refused": True}])
        self.assertEqual(session.command(["get", "text"]), {"refused": True})
