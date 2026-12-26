"""Test browser runtime membership through trusted admission and agent commands."""
import base64
from io import BytesIO
import json
from pathlib import Path
import socket
import tempfile
from threading import Event, Thread
import unittest
from unittest.mock import patch

from delegation import Binding, DelegatedSession, DelegationStore
from gateway import Runtime, Session, serve
from operator_status import OperatorSettings
from settings import SettingsChange, SettingsStore


READ = ["eval", "document.title"]
REFUSED = {"refused": True}


class IsolationTests(unittest.TestCase):
    def test_failed_listener_start_withdraws_only_its_owned_session(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "occupied"
            path.write_text("existing")
            owned = Session("first", lambda argv: "owned")
            with self.assertRaises(OSError):
                serve(path, owned, Event(), close_on_stop=True)
            self.assertEqual(path.read_text(), "existing")
            self.assertEqual(owned.command(READ), REFUSED)

    def test_short_lived_listener_preserves_its_borrowed_session(self):
        with tempfile.TemporaryDirectory() as directory:
            task = Session("peer", lambda argv: "same page")
            stop = Event()
            stop.set()
            serve(Path(directory) / "commands", task, stop)
            self.assertEqual(task.command(READ), {"result": "same page"})

    def test_conflict_withholds_until_last_incompatible_session_closes(self):
        with tempfile.TemporaryDirectory() as directory:
            store = SettingsStore(Path(directory) / "preferences", "owner")
            controls = OperatorSettings(store, profiles=("first", "peer"))
            runtime = Runtime(isolated=lambda: True, settings=store)
            first = Session("first", lambda argv: "first page", runtime=runtime)
            peer = Session("peer", lambda argv: "peer page", runtime=runtime)
            second_peer = Session("peer", lambda argv: "second peer page", runtime=runtime)

            self.assertIn("result", controls.apply(SettingsChange("profile", "enabled", "first"),
                                                  source="cli"))
            for task in first, peer, second_peer:
                self.assertEqual(task.command(READ), REFUSED)
            for profile in "peer", "first":
                with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
                    Session(profile, lambda argv: self.fail("inadmissible session ran"), runtime=runtime)

            peer.close()
            peer.close()
            self.assertEqual(second_peer.command(READ), REFUSED)
            first.close()
            self.assertEqual(second_peer.command(READ), {"result": "second peer page"})
            self.assertEqual(first.command(READ), REFUSED)
            self.assertEqual(peer.command(READ), REFUSED)
            self.assertFalse(peer.has_supervisor_isolation())
            rejoined = Session("peer", lambda argv: "new task", runtime=runtime)
            self.assertEqual(rejoined.command(READ), {"result": "new task"})

            with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
                Session("first", None, runtime=runtime)

    def test_close_fences_pending_socket_reply_and_listener_exit_withdraws_admission(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            store = SettingsStore(root / "preferences", "owner")
            controls = OperatorSettings(store, profiles=("first", "peer"))
            runtime = Runtime(isolated=lambda: True, settings=store)
            started, release, stop, ready = (Event() for _ in range(4))

            def ordinary(argv):
                started.set()
                if not release.wait(5):
                    raise TimeoutError
                return "superseded observation"

            first = Session("first", ordinary, runtime=runtime)
            peer = Session("peer", lambda argv: "peer page", runtime=runtime)
            path = root / "commands"
            listener = Thread(target=serve, args=(path, first, stop), kwargs={"ready": ready})
            listener.start()
            try:
                self.assertTrue(ready.wait(5))
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                    client.settimeout(5)
                    client.connect(str(path))
                    client.sendall(json.dumps(READ).encode() + b"\n")
                    self.assertTrue(started.wait(5))
                    self.assertIn("result", controls.apply(
                        SettingsChange("profile", "enabled", "first"), source="cli"))
                    self.assertEqual(peer.command(READ), REFUSED)
                    first.close()
                    release.set()
                    with client.makefile("rb") as reply:
                        self.assertEqual(json.loads(reply.readline()), REFUSED)
            finally:
                release.set()
                stop.set()
                listener.join(6)
            self.assertFalse(listener.is_alive())
            self.assertFalse(path.exists())
            self.assertEqual(peer.command(READ), {"result": "peer page"})

            grants = DelegationStore(root / "grants", clock=lambda: (100, 101))
            delegated = DelegatedSession(grants, Binding("owner", "agent", "task", "session", "peer"),
                                         peer, settings=controls)
            peer_listener = Thread(target=serve, args=(path, delegated, stop),
                                   kwargs={"ready": ready, "close_on_stop": True})
            ready.clear()
            stop.clear()
            peer_listener.start()
            try:
                self.assertTrue(ready.wait(5))
                with self.assertRaisesRegex(ValueError, "conflicting runtime mode"):
                    Session("first", None, runtime=runtime)
            finally:
                stop.set()
                peer_listener.join(6)
            self.assertFalse(peer_listener.is_alive())
            self.assertEqual(peer.command(READ), REFUSED)
            Session("first", None, runtime=runtime)

    def test_live_chrome_withholds_conflicting_reply_and_preserves_protected_peer(self):
        from PIL import Image
        from sanitizer.delivery import Identity
        from incidents import IncidentRuntime
        from protected import BrowserHost
        from test_protected import fixture

        with tempfile.TemporaryDirectory() as directory:
            store = SettingsStore(Path(directory) / "preferences", "demo")
            controls = OperatorSettings(store, profiles=("demo", "peer"))
            self.assertIn("result", controls.apply(SettingsChange("global", "on"), source="cli"))
            runtime = IncidentRuntime(isolated=lambda: True, settings=store)
            with fixture(runtime=runtime) as (initial, page, broker):
                host = initial.host
                initial.close()
                keeper = runtime.open_session("demo", lambda argv: page.evaluate(argv[1]), host=host)
                page.context.add_cookies([{
                    "name": "synthetic-session", "value": "signed-in", "url": "https://example.invalid",
                }])
                peer_page = page.context.new_page()
                peer_page.route("https://example.invalid/**", lambda route: route.fulfill(
                    content_type="text/html", body="<title>Peer</title><div>MarkerABC</div>"))
                peer_page.goto("https://example.invalid/peer")
                peer_host = BrowserHost(
                    broker, Identity("host", "demo", "agent-browser", "peer"),
                    peer_page, host.endpoint, lambda url, title: title == "Peer")
                peer = runtime.open_session("peer", lambda argv: peer_page.evaluate(argv[1]), host=peer_host)
                page.set_content("""<title>Demo</title><section aria-label="Record">MarkerABC</section>
                    <div style="position:absolute;left:100px;top:100px;width:80px;height:80px;background:red"></div>
                    <button onclick="window.calls=(window.calls||0)+1">MarkerABC</button>
                    <button onclick="window.calls=(window.calls||0)+1">Second control</button>""")
                broker.activate("demo", [{"rules": [
                    {"search": "MarkerABC", "replace": "Customer"},
                    {"region": [100, 100, 180, 180], "action": "mask"},
                ]}])

                def snapshot(task):
                    response = task.command(["snapshot"])
                    self.assertNotIn("MarkerABC", json.dumps(response))
                    return response["result"]

                def button(rows):
                    return next(row for row in rows if row["role"] == "button")

                rows = snapshot(keeper)
                reference = button(rows)["ref"]
                retained = next(row["ref"] for row in rows if row.get("name") == "Second control")
                record = next(row for row in rows if row.get("name") == "Record")
                self.assertEqual(keeper.command(["get", "html", record["ref"]]),
                                 {"result": "Customer"})
                self.assertEqual(button(rows)["name"], "Customer")
                self.assertTrue(any(row.get("name") == "Customer" for row in snapshot(peer)))
                frame = keeper.command(["screenshot"])["result"]
                with Image.open(BytesIO(base64.b64decode(frame["jpeg"], validate=True))) as image:
                    self.assertLess(image.crop((112, 112, 164, 164)).convert("L").getextrema()[1], 30)
                self.assertEqual(keeper.command(READ), REFUSED)
                self.assertEqual(keeper.command(["click", "button"]), REFUSED)

                dispatch = host.dispatch

                def conflict_after_action(argv):
                    self.assertEqual(dispatch(argv), {"clicked": True})
                    self.assertIn("result", controls.apply(
                        SettingsChange("profile", "disabled", "peer"), source="cli"))
                    return {"clicked": True}

                with patch.object(host, "dispatch", conflict_after_action):
                    self.assertEqual(keeper.command(["click", reference]), REFUSED)
                self.assertEqual(page.evaluate("window.calls"), 1)
                self.assertEqual(keeper.command(["snapshot"]), REFUSED)
                self.assertEqual(peer.command(READ), REFUSED)
                peer.close()
                self.assertEqual(keeper.command(["click", retained]), REFUSED)
                self.assertEqual(page.evaluate("window.calls"), 1)
                fresh_reference = button(snapshot(keeper))["ref"]
                self.assertEqual(keeper.command(["click", fresh_reference]), {"result": {"clicked": True}})
                self.assertEqual(page.evaluate("window.calls"), 2)

                self.assertIn("result", controls.apply(SettingsChange("master", "off"), source="cli"))
                successor = runtime.open_session("peer", lambda argv: peer_page.evaluate(argv[1]))
                self.assertEqual(keeper.command(["eval", "[document.title, document.cookie]"]),
                                 {"result": ["Demo", "synthetic-session=signed-in"]})
                self.assertEqual(successor.command(READ), {"result": "Peer"})
                self.assertEqual(peer.command(READ), REFUSED)
