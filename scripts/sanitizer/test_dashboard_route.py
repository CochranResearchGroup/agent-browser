"""Exercise the standalone dashboard against a synthetic ingress and private status socket."""

import json
import os
import secrets
import socket
import subprocess
import threading
import time
import unittest
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from gateway import Session, serve
from operator_status import OperatorSetup, OperatorStatus
from setup import SetupDiagnostics


class DashboardRoute(unittest.TestCase):
    def test_owner_and_selection_required(self):
        ticket = secrets.token_hex(16)

        class Ingress(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header(
                    "Remote-User",
                    "demo" if self.headers.get("Cookie") == ticket else "other",
                )
                self.end_headers()

            def log_message(self, *args):
                pass

        class SetupReply(SetupDiagnostics):
            def status(self, *, integration_enabled):
                return super().status(integration_enabled=integration_enabled) | {
                    "guidance": "fixture-private-instructions",
                    "unexpected": "fixture-private-site",
                }

        class DashboardStatus(OperatorStatus):
            malformed_setup = False

            def command(self, query):
                reply = super().command(query)
                if self.malformed_setup and query.get("action") == "setup":
                    return reply | {"refused": True}
                return reply

        with (
            TemporaryDirectory() as home,
            HTTPServer(("127.0.0.1", 0), Ingress) as http,
        ):
            target = Path(home) / "operator"
            editor_url = "https://sanitizer-editor.test/editor"
            setup = OperatorSetup("demo", SetupReply(), integration_enabled=lambda: False)
            status = DashboardStatus(
                "demo", "browser", "tab", Session("demo", None), editor_url=editor_url,
                setup=setup,
            )
            stop, ready = threading.Event(), threading.Event()
            ingress = threading.Thread(target=http.serve_forever)
            operator = threading.Thread(
                target=serve, args=(target, status, stop), kwargs={"ready": ready}
            )
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            env = {
                "HOME": home,
                "PATH": os.environ["PATH"],
                "AGENT_BROWSER_DASHBOARD": "1",
                "AGENT_BROWSER_DASHBOARD_BACKEND_ONLY": "1",
                "AGENT_BROWSER_DASHBOARD_PORT": str(port),
                "AGENT_BROWSER_DASHBOARD_AUTH_DIR": home + "/auth",
                "AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL": f"http://127.0.0.1:{http.server_port}/api/authz/forward-auth",
                "AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL": "https://fixture.invalid/",
                "AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET": str(target),
            }
            binary = os.environ.get("P318_BACKEND", os.environ["P318_CLI"])
            with open(binary, "rb") as executable:
                self.assertNotEqual(
                    executable.read(2),
                    b"#!",
                    "Set P318_BACKEND to the generation binary, not a launcher",
                )
            with subprocess.Popen(
                [binary], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            ) as backend:
                ingress.start()
                operator.start()
                try:
                    self.assertTrue(ready.wait(5))
                    # The backend hashes the executable before listening. Keep
                    # the bound generous enough for a debug binary under CI load.
                    deadline = time.monotonic() + 120
                    while time.monotonic() < deadline:
                        self.assertIsNone(backend.poll())
                        with socket.socket() as probe:
                            if not probe.connect_ex(("127.0.0.1", port)):
                                break
                        stop.wait(0.05)
                    else:
                        self.fail("dashboard listener unavailable")

                    def read(cookie, query="browserId=browser&tabId=tab"):
                        connection = HTTPConnection("127.0.0.1", port, timeout=10)
                        try:
                            headers = {"Cookie": cookie} if cookie else {}
                            connection.request(
                                "GET",
                                "/api/operator/sanitizer/status?" + query,
                                headers=headers,
                            )
                            reply = connection.getresponse()
                            return (
                                reply.status,
                                reply.getheader("Cache-Control"),
                                reply.read(),
                            )
                        finally:
                            connection.close()

                    self.assertEqual(read(None)[0], 401)
                    code, cache, body = read(ticket)
                    self.assertEqual(code, 200)
                    self.assertEqual(cache, "no-store")
                    self.assertEqual(
                        json.loads(body),
                        {
                            "enabled": False,
                            "connected": False,
                            "protection": None,
                            "lastDelivery": None,
                            "editorUrl": editor_url,
                        },
                    )
                    for invalid in (None, "http://sanitizer-editor.test/editor",
                                    "https://user@sanitizer-editor.test/editor",
                                    "https://sanitizer-editor.test/other",
                                    "https://sanitizer-editor.test/editor?q=anything",
                                    "https://sanitizer-editor.test/editor#fragment"):
                        with self.subTest(editor_url=invalid):
                            status.editor_url = invalid
                            code, _, body = read(ticket)
                            self.assertEqual(code, 200)
                            self.assertIsNone(json.loads(body)["editorUrl"])
                    self.assertEqual(read(ticket, "browserId=browser&tabId=other")[0], 404)
                    self.assertEqual(read(secrets.token_hex(16))[0], 404)

                    class ConnectedSession:
                        def command(self, _):
                            return {"result": {"enabled": True, "connected": True,
                                               "protection": "On", "lastDelivery": None}}

                    status.editor_url = editor_url
                    status.session = ConnectedSession()
                    preview_url = "https://sanitizer-editor.test/sanitizer/diagnostics"
                    status.preview_url = preview_url
                    code, _, body = read(ticket)
                    self.assertEqual(code, 200)
                    self.assertEqual(json.loads(body)["previewUrl"], preview_url)
                    self.assertNotIn("previewUrl", json.loads(read(secrets.token_hex(16))[2]))
                    status.preview_url = "https://another-editor.test/sanitizer/diagnostics"
                    self.assertNotIn("previewUrl", json.loads(read(ticket)[2]))

                    self.assertEqual(read(None, "action=setup")[0], 401)
                    self.assertEqual(read(secrets.token_hex(16), "action=setup")[0], 404)
                    self.assertEqual(read(ticket, "action=setup&action=setup")[0], 404)
                    self.assertEqual(read(ticket, "action=setup&owner=demo")[0], 404)
                    code, cache, body = read(ticket, "action=setup")
                    self.assertEqual(code, 200)
                    self.assertEqual(cache, "no-store")
                    self.assertEqual(json.loads(body), SetupDiagnostics().status(integration_enabled=False))
                    status.malformed_setup = True
                    self.assertEqual(read(ticket, "action=setup")[0], 404)
                finally:
                    backend.terminate()
                    stop.set()
                    http.shutdown()
                    ingress.join()
                    operator.join()
