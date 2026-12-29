"""Exercise owner settings through the real dashboard and CLI entry points."""
from contextlib import closing
import json
import os
import secrets
from pathlib import Path
import socket
import subprocess
import tempfile
from threading import Event, Thread
import time
import unittest
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore, serve_operator_cli
from gateway import Runtime, Session, serve
from operator_status import OperatorSettings
from settings import SettingsStore


URL = "/api/operator/sanitizer/settings"
HEADERS = {
    "Content-Type": "application/json",
    "Sec-Fetch-Site": "same-origin",
    "X-Agent-Browser-Sanitizer": "settings",
}


@unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
class SettingsSurfaces(unittest.TestCase):
    def test_separate_owner_cli_and_codex_connections(self):
        with tempfile.TemporaryDirectory(prefix="s-") as directory:
            root = Path(directory)
            profile = "demo"
            store = SettingsStore(root / "settings", "owner", clock=lambda: (100, 101))
            settings = OperatorSettings(store, profiles=(profile,))
            session = Session(profile, lambda argv: "page", runtime=Runtime(isolated=lambda: True, settings=store))
            binding = Binding("owner", "agent", "task", "session", profile)
            grants = DelegationStore(root / "grants", clock=lambda: (100, 101))
            delegate = DelegatedSession(grants, binding, session, settings=settings)
            stop, ready = Event(), Event()
            agent_socket = root / "agent"
            agent_thread = Thread(target=serve, args=(agent_socket, delegate, stop), kwargs={"ready": ready})
            agent_thread.start()
            env = {"PATH": os.environ["PATH"], "HOME": directory}
            agent_env = env | {"AGENT_BROWSER_SANITIZER_SOCKET": str(agent_socket)}

            def cli(*args, stdin=subprocess.DEVNULL, environment=env):
                return subprocess.run([os.environ["P319_CLI"], *args], input=None, stdin=stdin,
                                      env=environment, capture_output=True, text=True, timeout=10)

            def owner(*args, command="settings"):
                control, frontend = socket.socketpair()
                with control, frontend:
                    server = Thread(target=serve_operator_cli, args=(control,), kwargs={"settings": settings})
                    server.start()
                    try:
                        reply = cli("sanitizer", command, *args, "--operator", stdin=frontend)
                        self.assertEqual(reply.returncode, 0, reply.stderr)
                        return json.loads(reply.stdout)["result"]
                    finally:
                        frontend.close()
                        server.join(5)

            try:
                self.assertTrue(ready.wait(5))
                self.assertFalse(owner()["globalEnabled"])
                self.assertEqual(cli("sanitizer", "settings", "master", "off", "--operator",
                                     environment=agent_env).returncode, 1)
                self.assertEqual(cli("sanitizer", "settings", "master", "off", "--operator").returncode, 1)
                self.assertEqual(owner("profile", profile, "enabled")["profiles"][profile]["configured"], "enabled")
                self.assertEqual(cli("eval", "document.title", environment=agent_env).returncode, 1)
                host = CodexIngress(grants, binding, task_deadline=200, settings=store)
                command = host.authorized_command("turn", "Turn off the Sanitizer master switch.")
                self.assertEqual(command[:-1], ["sanitizer", "settings", "master", "off", "--delegation-id"])
                denied = cli(*command[:3], "on", *command[4:], environment=agent_env)
                self.assertEqual(denied.returncode, 1)
                delegated = cli(*command, environment=agent_env)
                self.assertEqual(delegated.returncode, 0, delegated.stderr)
                self.assertEqual(json.loads(delegated.stdout)["result"]["authority"], "delegated")
                eval_reply = cli("eval", "document.title", environment=agent_env)
                self.assertEqual(eval_reply.returncode, 0, eval_reply.stderr)
                self.assertEqual(json.loads(eval_reply.stdout)["result"], "page")
                self.assertEqual(owner("master", "on")["profiles"][profile],
                                 {"configured": "enabled", "effectiveEnabled": True})
                command = host.authorized_command("override-turn", "Temporarily disable Sanitizer")
                reply = cli(*command, environment=agent_env)
                self.assertEqual(reply.returncode, 0, reply.stderr)
                override_id = json.loads(reply.stdout)["result"]["overrideId"]
                entries = owner(command="overrides")["temporaryOverrides"]
                self.assertEqual([(row["id"], row["scope"]) for row in entries], [(override_id, "task")])
                self.assertEqual(cli("eval", "document.title", environment=agent_env).returncode, 0)
                self.assertEqual(cli("sanitizer", "overrides", "revoke", override_id, "--operator",
                                     environment=agent_env).returncode, 1)
                self.assertEqual(owner("revoke", override_id, command="overrides")["temporaryOverrides"], [])
                self.assertEqual(cli("eval", "document.title", environment=agent_env).returncode, 1)
                denied_suspend = cli("sanitizer", "overrides", "suspend", "60", "--operator",
                                     environment=agent_env)
                self.assertEqual(denied_suspend.returncode, 1)
                suspended = owner("suspend", "60", command="overrides")["globalSuspension"]
                self.assertEqual(suspended["expiresAt"], 160)
                self.assertEqual(cli("eval", "document.title", environment=agent_env).returncode, 0)
                history = owner("activity", command="overrides")["activity"]
                self.assertEqual((history[-1]["operator"], history[-1]["action"], history[-1]["source"]),
                                 ("owner", "suspend-global", "cli"))
                self.assertIsNone(owner("master", "on")["globalSuspension"])
                self.assertEqual(cli("eval", "document.title", environment=agent_env).returncode, 1)
            finally:
                stop.set()
                agent_thread.join(5)

    def test_dashboard_rejects_cross_origin_and_saves_owner_choices_without_a_tab(self):
        self._exercise_settings_http(native_stream=False)

    def test_native_stream_applies_fragmented_request_after_owner_verification(self):
        self._exercise_settings_http(native_stream=True)

    def _exercise_settings_http(self, *, native_stream):
        class VerifyIngress(BaseHTTPRequestHandler):
            def do_GET(self):
                cookie = self.headers.get("Cookie")
                self.send_response(200 if cookie else 401)
                if cookie:
                    self.send_header("Remote-User", "demo" if cookie == "fixture=owner" else "other")
                self.end_headers()

            def log_message(self, *_):
                pass

        with tempfile.TemporaryDirectory(prefix="s-") as directory, ThreadingHTTPServer(
            ("127.0.0.1", 0), VerifyIngress
        ) as ingress:
            root = Path(directory)
            def clock():
                return 100, 101

            store = SettingsStore(root / "preferences", "demo", clock=clock)
            settings = OperatorSettings(store, profiles=("default",))
            grants = DelegationStore(root / "grants", clock=clock)
            binding = Binding("demo", "assigned-agent", "browser-task", "session", "default")
            task = DelegatedSession(grants, binding, Session(
                "default", lambda _: "ordinary", runtime=Runtime(isolated=lambda: True, settings=store),
            ), settings=settings)
            stop, ready = Event(), Event()
            operator_socket = root / "operator"
            operator_thread = Thread(target=serve, args=(operator_socket, settings, stop), kwargs={"ready": ready})
            ingress_thread = Thread(target=ingress.serve_forever)
            with socket.socket() as probe:
                probe.bind(("127.0.0.1", 0))
                port = probe.getsockname()[1]
            env = {
                "HOME": directory, "PATH": os.environ["PATH"],
                "AGENT_BROWSER_DASHBOARD": "1",
                "AGENT_BROWSER_DASHBOARD_BACKEND_ONLY": "1",
                "AGENT_BROWSER_DASHBOARD_PORT": str(port),
                "AGENT_BROWSER_DASHBOARD_AUTH_DIR": str(root / "auth"),
                "AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL": f"http://127.0.0.1:{ingress.server_port}/api/authz/forward-auth",
                "AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL": "https://fixture.invalid/",
                "AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET": str(operator_socket),
            }
            if native_stream:
                env.pop("AGENT_BROWSER_DASHBOARD")
                env.update({
                    "AGENT_BROWSER_HOME": str(root / "home"),
                    "AGENT_BROWSER_SOCKET_DIR": str(root / "sockets"),
                    "AGENT_BROWSER_RUNTIME_HOST_PROCESS": "1",
                    "AGENT_BROWSER_DAEMON_AUTH_TOKEN": secrets.token_hex(32),
                    "AGENT_BROWSER_SESSION": "settings-fixture",
                    "AGENT_BROWSER_STREAM_PORT": str(port),
                    "AGENT_BROWSER_STREAM_PORT_STRICT": "1",
                    "AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY": "disabled",
                    "AGENT_BROWSER_EXECUTABLE_PATH": str(root / "browser-must-not-launch"),
                    "XDG_RUNTIME_DIR": str(root / "runtime"),
                })

            def call(method="GET", *, cookie="fixture=owner", headers=None, body=None, path=URL):
                with closing(HTTPConnection("127.0.0.1", port, timeout=10)) as connection:
                    connection.request(method, path, body=body,
                                       headers=({"Cookie": cookie} if cookie else {}) | (headers or {}))
                    reply = connection.getresponse()
                    return reply.status, reply.getheader("Cache-Control"), json.loads(reply.read())

            with subprocess.Popen([os.environ["P319_CLI"]], env=env, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL) as backend:
                operator_thread.start()
                ingress_thread.start()
                try:
                    self.assertTrue(ready.wait(5))
                    deadline = time.monotonic() + 90
                    while time.monotonic() < deadline:
                        self.assertIsNone(backend.poll(), "dashboard exited")
                        with socket.socket() as probe:
                            if not probe.connect_ex(("127.0.0.1", port)):
                                break
                        stop.wait(0.05)
                    else:
                        self.fail("dashboard listener unavailable")
                    self.assertEqual(call(cookie=None)[0], 401)
                    self.assertEqual(call(cookie="fixture=agent")[0], 404)
                    code, cache, initial = call()
                    self.assertEqual((code, cache), (200, "no-store"))
                    payload = dict(setting="global", value="on", revision=initial["revision"])
                    denied = call("POST", headers=HEADERS | {"Sec-Fetch-Site": "cross-site"},
                                  body=json.dumps(payload))
                    self.assertEqual(denied, (403, "no-store", {"error": "same_origin_dashboard_required"}))
                    self.assertEqual(call("POST", headers={"Content-Type": "application/json"},
                                          body=json.dumps(payload))[0], 403)
                    self.assertEqual(call("POST", cookie="fixture=agent", headers=HEADERS,
                                          body=json.dumps(payload))[0], 404)
                    self.assertEqual(call("POST", headers=HEADERS,
                                          body=json.dumps(payload | {"owner": "demo"}))[0], 400)
                    self.assertEqual(call("POST", headers=HEADERS,
                                          body=json.dumps(payload | {"profile": None}))[0], 400)
                    self.assertEqual(call()[2], initial)
                    fragment = json.dumps(payload).encode()
                    with closing(HTTPConnection("127.0.0.1", port, timeout=10)) as client:
                        client.putrequest("POST", URL)
                        for name, value in (HEADERS | {
                            "Cookie": "fixture=owner", "Content-Length": str(len(fragment)),
                        }).items():
                            client.putheader(name, value)
                        client.endheaders()
                        stop.wait(0.05)
                        client.send(fragment)
                        reply = client.getresponse()
                        self.assertEqual(reply.status, 200)
                        self.assertTrue(json.loads(reply.read())["globalEnabled"])
                    self.assertEqual(call("POST", headers=HEADERS, body=json.dumps(payload))[0], 409)
                    command = CodexIngress(grants, binding, task_deadline=200, settings=store).authorized_command(
                        "turn", "Temporarily disable Sanitizer for this session")
                    override_id = task.command(command)["result"]["overrideId"]
                    state = call()[2]
                    self.assertEqual(state["temporaryOverrides"], [{
                        "agent": "assigned-agent", "enabled": False, "expiresAt": 200,
                        "id": override_id, "operator": "demo", "scope": "session", "target": "session",
                    }])
                    revoke = dict(setting="revoke-override", value=override_id, revision=state["revision"])
                    self.assertEqual(call("POST", cookie="fixture=agent", headers=HEADERS,
                                          body=json.dumps(revoke))[0], 404)
                    self.assertEqual(call("POST", headers=HEADERS | {"Sec-Fetch-Site": "cross-site"},
                                          body=json.dumps(revoke))[0], 403)
                    if native_stream:
                        code, cache, response = call("POST", headers=HEADERS, body=json.dumps(revoke))
                        self.assertEqual((code, cache, response["temporaryOverrides"]), (200, "no-store", []))
                        suspend = dict(setting="suspend-global", value="60", revision=response["revision"])
                        self.assertEqual(call("POST", cookie="fixture=agent", headers=HEADERS,
                                              body=json.dumps(suspend))[0], 404)
                        code, cache, response = call("POST", headers=HEADERS, body=json.dumps(suspend))
                        self.assertEqual((code, cache), (200, "no-store"))
                        self.assertEqual(response["globalSuspension"]["expiresAt"], 160)
                        self.assertFalse(response["profiles"]["default"]["effectiveEnabled"])
                        self.assertEqual(response["activity"][-1]["action"], "suspend-global")
                        revoke_suspension = dict(setting="revoke-override",
                                                 value=response["globalSuspension"]["id"],
                                                 revision=response["revision"])
                        code, cache, response = call("POST", headers=HEADERS, body=json.dumps(revoke_suspension))
                        self.assertEqual((code, cache, response["globalSuspension"]), (200, "no-store", None))
                        self.assertEqual(response["activity"][-1]["outcome"], "revoked")
                        self.assertTrue(response["profiles"]["default"]["effectiveEnabled"])
                    else:
                        self._dashboard_panel(root, call)
                finally:
                    backend.terminate()
                    stop.set()
                    ingress.shutdown()
                    operator_thread.join(5)
                    ingress_thread.join(5)

    def _dashboard_panel(self, root, call):
        from playwright.sync_api import expect, sync_playwright
        from test_dashboard_editor import dashboard_bundle

        bundle = dashboard_bundle(root)

        class DashboardFixture(BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/":
                    return self.reply(200, "text/html",
                        b'<div id="root"></div><script src="/bundle.js"></script>')
                if self.path == "/bundle.js":
                    return self.reply(200, "application/javascript", bundle)
                if self.path == URL:
                    return self.forward()
                return self.reply(404, "application/json", b"{}")

            def do_POST(self):
                return self.forward()

            def forward(self):
                headers = {name: self.headers[name] for name in HEADERS if name in self.headers}
                length = int(self.headers.get("Content-Length", 0))
                body = self.rfile.read(length) if length else None
                status, _, response = call(self.command, headers=headers, body=body, path=self.path)
                return self.reply(status, "application/json", json.dumps(response).encode())

            def reply(self, status, content_type, body):
                self.send_response(status)
                self.send_header("Cache-Control", "no-store")
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        with ThreadingHTTPServer(("127.0.0.1", 0), DashboardFixture) as http, sync_playwright() as driver:
            frontend = Thread(target=http.serve_forever)
            frontend.start()
            try:
                browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
                try:
                    page = browser.new_page()
                    page.goto(f"http://127.0.0.1:{http.server_port}/")
                    page.get_by_role("button", name="Sanitizer:", exact=False).click()
                    page.get_by_role("tab", name="Protection settings").click()
                    expect(page.get_by_role("heading", name="Temporary overrides")).to_be_visible()
                    expect(page.get_by_text("assigned-agent", exact=True)).to_be_visible()
                    expect(page.locator('time[datetime="1970-01-01T00:03:20.000Z"]')).to_be_visible()
                    page.get_by_role("button", name="Revoke session override for assigned-agent").click()
                    expect(page.get_by_text("No active temporary overrides.")).to_be_visible()
                    self.assertEqual(call()[2]["temporaryOverrides"], [])
                    page.get_by_role("tab", name="Profiles and applications").click()
                    choice = page.get_by_label("Configured choice")
                    expect(choice).to_have_value("inherit")
                    choice.select_option("enabled")
                    expect(choice).to_have_value("enabled")
                    expect(page.get_by_text("Settings saved.", exact=True)).to_be_visible()
                    standing = page.get_by_label("Standing task instruction")
                    standing.select_option("disabled")
                    expect(standing).to_have_value("disabled")
                    self.assertEqual(call()[2]["standingOverrides"], {"default": "disabled"})
                    standing.select_option("inherit")
                    expect(standing).to_have_value("inherit")
                    page.get_by_role("tab", name="Protection settings").click()
                    page.get_by_role("button", name="Suspend across Agent Browser").click()
                    expect(page.get_by_role("button", name="Re-enable Sanitizer now")).to_be_visible()
                    self.assertEqual(call()[2]["globalSuspension"]["expiresAt"], 400)
                    expect(page.get_by_text("Global suspension authorized by demo.", exact=False)).to_be_visible()
                    page.get_by_role("button", name="Re-enable Sanitizer now").click()
                    expect(page.get_by_role("button", name="Turn master switch off")).to_be_visible()
                    self.assertIsNone(call()[2]["globalSuspension"])
                    page.get_by_role("button", name="Turn master switch off").click()
                    expect(page.get_by_role("button", name="Turn master switch on")).to_be_visible()
                    page.get_by_role("tab", name="Profiles and applications").click()
                    expect(choice).to_have_value("enabled")
                    self.assertEqual(call()[2]["profiles"]["default"],
                                     {"configured": "enabled", "effectiveEnabled": False})
                    effective = page.locator("dl").filter(has_text="Effective integration setting").locator("dd")
                    expect(effective).to_have_text("Disabled")
                    page.get_by_role("tab", name="Protection settings").click()
                    page.get_by_role("button", name="Turn master switch on").click()
                    expect(page.get_by_role("button", name="Turn master switch off")).to_be_visible()
                    page.get_by_role("tab", name="Profiles and applications").click()
                    expect(choice).to_have_value("enabled")
                    expect(effective).to_have_text("Enabled")
                    choice.select_option("disabled")
                    expect(effective).to_have_text("Disabled")
                    choice.select_option("inherit")
                    expect(effective).to_have_text("Enabled")
                    self.assertEqual(call()[2]["profiles"]["default"],
                                     {"configured": "inherit", "effectiveEnabled": True})
                    page.get_by_role("tab", name="Protection settings").click()
                    page.get_by_role("button", name="Disable by default").click()
                    expect(page.get_by_role("button", name="Enable by default")).to_be_visible()
                    page.get_by_role("tab", name="Profiles and applications").click()
                    expect(choice).to_have_value("inherit")
                    expect(effective).to_have_text("Disabled")
                finally:
                    browser.close()
            finally:
                http.shutdown()
                frontend.join(5)
