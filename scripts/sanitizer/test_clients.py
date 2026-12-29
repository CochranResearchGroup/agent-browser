"""Exercise protected client bytes on one synthetic Chromium fixture."""
import base64
from contextlib import ExitStack, contextmanager, nullcontext
from functools import partial
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
import json
import os
from pathlib import Path
import select
import socket
import subprocess
from tempfile import TemporaryDirectory
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from PIL import Image

from gateway import Policy, Runtime, serve
from retained import RetainedObservation, RetainedSource
from settings import SettingsChange, SettingsStore
from test_protected import fixture

MODULE = Path(__file__).resolve().with_name("protected-client.mjs")
REFUSAL = {"refused": True}
MARKER = "MarkerABC"
EXPRESSION = "document.querySelector('button').textContent"
RETAINED_ID = "4" * 32
RETAINED_OTHER = "5" * 32
RETAINED_DATA = {"kind": "history", "contentType": "text/plain", "observation": "Public Customer"}


def retained_fixture():
    row = RetainedObservation(
        RETAINED_ID, "history", "text/plain", "demo", "demo",
        "https://example.invalid/demo", "Demo", lambda: "Public MarkerABC", lambda: True)
    return RetainedSource("demo", lambda record: nullcontext(row if record == RETAINED_ID else None))



class UnixHTTP(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=40)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(str(self.path))


@contextmanager
def start_process(env, *command):
    process = subprocess.Popen(
        command,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
        text=True,
    )
    try:
        yield process
    finally:
        if process.poll() is None:
            process.terminate()
        process.communicate(timeout=10)


class ClientParity(unittest.TestCase):
    def run_fixture(self, check, *, disabled=False, disconnected=False, expected_clicks=5,
                    settings=None, live_fixture=False, retained=None, expected_evaluations=None):
        available = True
        runtime = Runtime(isolated=lambda: True, settings=settings) if settings else None
        with (
            fixture(processing_available=lambda: available, runtime=runtime,
                    retained=retained) as (session, page, broker),
            TemporaryDirectory() as directory,
            ExitStack() as cleanup,
        ):
            root = Path(directory)
            gateway = root / "gateway"
            http = root / "http"
            env = {
                "PATH": os.environ["PATH"],
                "HOME": directory,
                "AGENT_BROWSER_SANITIZER_SOCKET": str(gateway),
                "AGENT_BROWSER_SANITIZER_HTTP_SOCKET": str(http),
            }
            def ordinary(argv):
                if argv == ["snapshot"]:
                    return page.locator("button").inner_text()
                if argv == ["screenshot"]:
                    return {"jpeg": base64.b64encode(page.screenshot(type="jpeg")).decode(),
                            "metadata": {"url": page.url, "title": page.title()}}
                if len(argv) == 2 and argv[0] == "eval":
                    return page.evaluate(argv[1])
                raise ValueError()

            session.ordinary = ordinary
            if live_fixture:
                page.locator("button").evaluate("button => {"
                    "button.style.font = 'bold 42px Arial';"
                    "button.insertAdjacentHTML('afterend', '<p>Public control</p>"
                    "<section aria-label=\"Safe DOM\"><p>MarkerABC</p></section>');"
                    "}")
                page.locator("body").evaluate("body => {"
                    "body.insertAdjacentHTML('beforeend', '<div style=\"position:absolute;left:200px;"
                    "top:160px;width:80px;height:40px;background:red\"></div>');"
                    "}")
                broker.activate("demo", [{"rules": [
                    {"search": MARKER, "replace": "Customer"},
                    {"region": [200, 160, 280, 200], "action": "mask"},
                ]}])
            if disabled:
                session.configure(Policy(False))
            if disconnected:
                self.assertIn("result", session.command(["snapshot"]))
                available = False
                broker._configure("demo", {"pass_on_outage": True})
                endpoint = Path(session.host.endpoint)
                offline = endpoint.with_name("offline")
                endpoint.rename(offline)
                cleanup.callback(offline.rename, endpoint)

            stop, ready = threading.Event(), threading.Event()
            results = []

            def client():
                try:
                    if not ready.wait(5):
                        self.fail("gateway did not start listening")
                    check(env, http)
                except BaseException as error:
                    results.append(error)
                finally:
                    stop.set()

            worker = threading.Thread(target=client)
            worker.start()
            try:
                # Sync Playwright calls stay on the thread that created it.
                serve(gateway, session, stop, ready=ready)
            finally:
                stop.set()
                worker.join(timeout=45)
            self.assertFalse(worker.is_alive())
            if results:
                raise results[0]
            self.assertEqual(page.evaluate("window.calls"),
                             None if disabled or disconnected else expected_clicks)
            self.assertEqual(page.evaluate("window.evaluations"), expected_evaluations)

    def cli(self, env, command, params):
        args = {
            "snapshot": ["snapshot"],
            "title": ["get", "title"],
            "text": ["get", "text", params.get("ref", "")],
            "visible": ["is", "visible", params.get("ref", "")],
            "click": ["click", params.get("ref", "")],
            "eval": ["eval", params.get("expression", MARKER)],
            "url": ["get", "url"],
            "html": ["get", "html", params.get("ref", "")],
            "screenshot": ["screenshot"],
            "status": ["sanitizer", "status"],
            "console": ["console"],
            "errors": ["errors"],
            "network": ["network", "requests"],
            "download": ["download", "@e1"],
            "artifact": ["screenshot", "result.png"],
            "history": ["history"],
        }[command]
        run = subprocess.run([os.environ["P318_CLI"], *args], env=env,
                             capture_output=True, text=True, timeout=40)
        if run.returncode:
            self.assertEqual(run.stdout, "")
            self.assertNotIn(MARKER, run.stderr)
            return REFUSAL
        self.assertEqual(run.stderr, "")
        return json.loads(run.stdout)

    def node(self, env, adapter, request):
        command = ["node", str(MODULE), adapter]
        if adapter == "js":
            source = f"""
                import {{createProtectedClient}} from {json.dumps(MODULE.as_uri())};
                let input = "";
                for await (const chunk of process.stdin) input += chunk;
                const {{operation, arguments: args}} = JSON.parse(input);
                console.log(JSON.stringify(await createProtectedClient()(operation, args)));
            """
            command = ["node", "--input-type=module", "-e", source]
        run = subprocess.run(command, env=env, input=json.dumps(request) + "\n",
                             capture_output=True, text=True, timeout=40)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stderr, "")
        return json.loads(run.stdout)

    def js(self, env, command, params):
        return self.node(env, "js", {"operation": command, "arguments": params})

    def job(self, env, command, params):
        return self.node(env, "job", {"operation": command, "arguments": params})

    def mcp(self, process, command, params):
        result = self.rpc(process, "tools/call", {"name": command, "arguments": params})
        reply = result["structuredContent"]
        self.assertEqual(json.loads(result["content"][0]["text"]), reply)
        self.assertEqual(result.get("isError", False), "refused" in reply)
        return reply

    def test_retained_node_clients_apply_source_access_and_current_rules(self):
        def check(env, http):
            with self.channels(env, http) as clients:
                for enabled in (True, False, True):
                    settings.change(SettingsChange("master", "on" if enabled else "off"), source="cli")
                    observation = RETAINED_DATA if enabled else {
                        **RETAINED_DATA, "observation": "Public MarkerABC",
                    }
                    for name in ("JavaScript", "job", "MCP", "HTTP"):
                        with self.subTest(client=name, enabled=enabled):
                            call = clients[name]
                            self.assertEqual(call("retained_read", {"recordId": RETAINED_ID}),
                                             {"result": observation})
                            self.assertEqual(call("retained_read", {"recordId": RETAINED_OTHER}),
                                             {"refused": "retained_observation_withheld"})
                            self.assertEqual(call("retained_read", {"recordId": RETAINED_ID, "original": True}),
                                             REFUSAL)

        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            settings.change(SettingsChange("global", "on"), source="cli")
            self.run_fixture(check, expected_clicks=None, settings=settings, retained=retained_fixture())

    def test_retained_native_cli_and_mcp_apply_source_access_and_current_rules(self):
        def check(env, _):
            binary = os.environ["P319_CLI"]
            ok = subprocess.run([binary, "retained", "read", RETAINED_ID], env=env,
                                capture_output=True, text=True, timeout=30)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            self.assertEqual(json.loads(ok.stdout), {"result": RETAINED_DATA})
            withheld = subprocess.run([binary, "retained", "read", RETAINED_OTHER], env=env,
                                      capture_output=True, text=True, timeout=30)
            self.assertEqual((withheld.returncode, withheld.stdout), (1, ""))
            self.assertIn("authorized record owner", withheld.stderr)
            with start_process(env, binary, "mcp", "serve") as process:
                names = {tool["name"] for tool in self.rpc(process, "tools/list", {})["tools"]}
                name = "browser_read_retained"
                self.assertIn(name, names)
                ok = self.rpc(process, "tools/call", {"name": name,
                              "arguments": {"recordId": RETAINED_ID}})
                self.assertFalse(ok["isError"])
                self.assertEqual(ok["structuredContent"]["data"], RETAINED_DATA)
                for args in ({"recordId": RETAINED_OTHER}, {"recordId": RETAINED_ID, "path": "/tmp/raw"}):
                    response = self.rpc(process, "tools/call", {"name": name, "arguments": args})
                    self.assertTrue(response["isError"])
                    self.assertEqual(response["structuredContent"]["code"],
                                     "retained_observation_withheld")

        self.run_fixture(check, expected_clicks=None, retained=retained_fixture())

    def test_native_mcp_uses_supervised_gateway(self):
        def native_call(process, name, arguments):
            result = self.rpc(process, "tools/call", {"name": name, "arguments": arguments})
            payload = json.loads(result["content"][0]["text"])
            self.assertEqual(payload["tool"], name)
            self.assertEqual(result["isError"], not payload["success"])
            return payload

        def check(env, _):
            with start_process(env, os.environ["P319_CLI"], "mcp", "serve") as process:
                self.assertEqual(self.rpc(process, "initialize", {})["serverInfo"]["name"],
                                 "agent-browser")
                names = {tool["name"] for tool in self.rpc(process, "tools/list", {})["tools"]}
                self.assertIn("browser_snapshot", names)
                self.assertNotIn("browser_console", names)
                script = f"window.evaluations = (window.evaluations || 0) + 1; {EXPRESSION}"
                expression = {"action": "evaluate", "params": {"script": script}}
                self.assertEqual(native_call(process, "browser_command", expression)["code"],
                                 "sanitizer_withheld")
                snapshot = native_call(process, "browser_snapshot", {})
                self.assertNotIn(MARKER, json.dumps(snapshot))
                rows = snapshot["data"]
                ref, button = next((ref, row) for ref, row in rows["refs"].items() if row["role"] == "button")
                self.assertIn(f'button "Customer" [ref={ref}]', rows["snapshot"])
                self.assertEqual(button["name"], "Customer")
                selector = {"selector": "@" + ref}
                self.assertEqual(native_call(process, "browser_get_text", selector)["data"],
                                 {"text": "Customer"})
                for name, params in (("browser_console", {}),
                                     ("browser_snapshot", {"taskId": "other-task"}),
                                     ("browser_screenshot", {"path": "result.png"})):
                    denied = native_call(process, name, params)
                    self.assertIsNone(denied["data"])
                    self.assertEqual(denied["code"], "sanitizer_withheld")
                resources = self.rpc(process, "resources/list", {})
                self.assertEqual(resources, {"resources": []})
                archived = self.rpc_message(process, "resources/read", {"uri": "agent-browser://jobs"})
                self.assertEqual(archived["error"], {"code": -32601, "message": "Method not found"})
                self.assert_image({"result": native_call(process, "browser_screenshot", {})["data"]})
                self.assertEqual(native_call(process, "browser_click", selector)["data"],
                                 {"clicked": selector["selector"]})
                settings.change(SettingsChange("master", "off"), source="cli")
                self.assertEqual(native_call(process, "browser_snapshot", {})["data"]["snapshot"], MARKER)
                self.assertFalse(native_call(process, "sanitizer_status", {})["data"]["enabled"])
                self.assertEqual(native_call(process, "browser_command", expression)["data"],
                                 {"result": MARKER})
                self.assertEqual(native_call(process, "browser_command", {
                    **expression, "params": {"script": script, "target": "other-task"},
                })["code"], "sanitizer_withheld")
                settings.change(SettingsChange("master", "on"), source="cli")
                self.assertEqual(native_call(process, "browser_command", expression)["code"],
                                 "sanitizer_withheld")
                retained = next(value for value, row in rows["refs"].items() if row.get("name") == "Safe DOM")
                denied = native_call(process, "browser_get_html", {"selector": "@" + retained})
                self.assertEqual(denied["code"], "sanitizer_withheld")

        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            settings.change(SettingsChange("global", "on"), source="cli")
            self.run_fixture(check, expected_clicks=1, settings=settings, live_fixture=True,
                             retained=retained_fixture(), expected_evaluations=1)

    def test_dashboard_agent_exec_uses_bound_gateway(self):
        class Verifier(BaseHTTPRequestHandler):
            def do_GET(self):
                peer = {"test=agent": "synthetic-agent", "test=peer": "synthetic-peer"}.get(
                    self.headers.get("Cookie"))
                self.send_response(200 if peer else 401)
                if peer:
                    self.send_header("Remote-User", peer)
                self.end_headers()

            def log_message(self, *_):
                pass

        def check(env, _):
            with ThreadingHTTPServer(("127.0.0.1", 0), Verifier) as verifier:
                worker = threading.Thread(target=verifier.serve_forever)
                worker.start()
                try:
                    dashboard_socket = str(Path(env["AGENT_BROWSER_SANITIZER_SOCKET"]).with_name("dashboard"))
                    dashboard = dict(env, AGENT_BROWSER_DASHBOARD="1",
                                     AGENT_BROWSER_DASHBOARD_BACKEND_ONLY="1",
                                     AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET=dashboard_socket,
                                     AGENT_BROWSER_SANITIZER_DASHBOARD_AGENT="synthetic-agent",
                                     AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL="https://fixture.invalid/",
                                     AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL=(
                                         f"http://127.0.0.1:{verifier.server_port}/api/authz/forward-auth"))
                    with TemporaryDirectory() as peer_dir:
                        wrong = dict(dashboard, AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET=f"{peer_dir}/dashboard")
                        denied = subprocess.run([os.environ["P319_CLI"]], env=wrong,
                                                capture_output=True, text=True, timeout=10)
                        self.assertEqual((denied.returncode, denied.stdout), (1, ""))
                        self.assertFalse(Path(peer_dir, "dashboard").exists())
                    # Own the backend directly. Terminating a package launcher leaves
                    # its dashboard child holding the response pipes and listener.
                    backend = os.environ.get("P318_BACKEND", os.environ["P319_CLI"])
                    with open(backend, "rb") as executable:
                        self.assertNotEqual(executable.read(2), b"#!",
                                            "Set P318_BACKEND to the generation binary")
                    with start_process(dashboard, backend) as process:
                        self.assertTrue(select.select([process.stdout], [], [], 10)[0])
                        self.assertEqual(process.stdout.readline().strip(), "ready")
                        self.assertEqual(Path(dashboard_socket).stat().st_mode & 0o777, 0o600)

                        def call(args, *, cookie="test=agent", path="/api/exec"):
                            connection = UnixHTTP(dashboard_socket)
                            try:
                                connection.request("POST", path, json.dumps({"args": args}),
                                                   {"Cookie": cookie, "Content-Type": "application/json"})
                                response = connection.getresponse()
                                self.assertEqual(response.getheader("Cache-Control"), "no-store")
                                return response.status, json.loads(response.read())
                            finally:
                                connection.close()

                        for cookie in ("", "test=peer"):
                            self.assertEqual(call(["snapshot"], cookie=cookie), (403, REFUSAL))
                        self.assertEqual(call(["snapshot", "--session", "other-task"]), (403, REFUSAL))
                        status, reply = call(["snapshot"])
                        self.assertEqual(status, 200)
                        self.assertTrue(reply["success"])
                        self.assertNotIn(MARKER, json.dumps(reply))
                        rows = json.loads(reply["stdout"])["result"]
                        button = next(row for row in rows if row["role"] == "button")
                        self.assertEqual(button["name"], "Customer")
                        status, text_reply = call(["get", "text", button["ref"]])
                        self.assertEqual(status, 200)
                        self.assertEqual(json.loads(text_reply["stdout"]), {"result": "Customer"})
                        unsupported = (["console"], ["errors"], ["network", "requests"],
                                       ["download", "@e1"], ["artifact", "read", "previous"], ["history"],
                                       ["screenshot", "raw.jpg"])
                        for args in (["eval", EXPRESSION], *unsupported):
                            self.assertEqual(call(args), (403, REFUSAL))
                        read = ["retained", "read", RETAINED_ID]
                        status, retained = call(read)
                        self.assertEqual(status, 200)
                        self.assertEqual(json.loads(retained["stdout"]), {"result": RETAINED_DATA})
                        self.assertEqual(call(read, cookie="test=peer"), (403, REFUSAL))
                        self.assertEqual(call(["retained", "read", RETAINED_OTHER]), (403, REFUSAL))
                        for path in ("/api/session-console", "/api/session-screenshot",
                                     "/api/service/request", "/api/operator/sanitizer/status"):
                            self.assertEqual(call(["snapshot"], path=path), (403, REFUSAL))
                        _, shot = call(["screenshot"])
                        self.assert_image(json.loads(shot["stdout"]))
                        status, click_reply = call(["click", button["ref"]])
                        self.assertEqual(status, 200)
                        self.assertEqual(json.loads(click_reply["stdout"]), {"result": {"clicked": True}})
                        settings.change(SettingsChange("master", "off"), source="cli")
                        for argv in (["snapshot"], ["eval", EXPRESSION]):
                            status, reply = call(argv)
                            self.assertEqual(status, 200)
                            self.assertEqual(json.loads(reply["stdout"]), {"result": MARKER})
                        status, retained = call(read)
                        self.assertEqual(status, 200)
                        self.assertEqual(json.loads(retained["stdout"]), {"result": {
                            **RETAINED_DATA, "observation": "Public MarkerABC",
                        }})
                        self.assertEqual(call(read, cookie="test=peer"), (403, REFUSAL))
                        for args in unsupported:
                            self.assertEqual(call(args), (403, REFUSAL))
                        settings.change(SettingsChange("master", "on"), source="cli")
                        self.assertEqual(call(["eval", EXPRESSION]), (403, REFUSAL))
                finally:
                    verifier.shutdown()
                    worker.join(timeout=5)

        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            settings.change(SettingsChange("global", "on"), source="cli")
            self.run_fixture(check, expected_clicks=1, settings=settings, live_fixture=True,
                             retained=retained_fixture())

    def assert_image(self, reply):
        self.assertNotIn(MARKER, json.dumps(reply))
        image = reply["result"]
        self.assertEqual(image["metadata"], {"url": "https://example.invalid/demo", "title": "Demo"})
        with Image.open(BytesIO(base64.b64decode(image["jpeg"], validate=True))) as jpeg:
            self.assertEqual(jpeg.format, "JPEG")
            self.assertLess(jpeg.crop((215, 175, 265, 190)).convert("L").getextrema()[1], 30)

    def rpc(self, process, method, params):
        return self.rpc_message(process, method, params)["result"]

    def rpc_message(self, process, method, params):
        process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": method,
                                        "params": params}) + "\n")
        process.stdin.flush()
        self.assertTrue(select.select([process.stdout], [], [], 40)[0], "MCP response timed out")
        line = process.stdout.readline()
        self.assertTrue(line, "MCP server closed without a response")
        reply = json.loads(line)
        self.assertEqual(reply["id"], 1)
        return reply

    def http(self, path, command=None, params=None, *, route="/protected"):
        connection = UnixHTTP(path)
        try:
            data = {"operation": command, "arguments": params} if command else {"action": "snapshot"}
            try:
                connection.request("POST", route, body=json.dumps(data),
                                   headers={"Content-Type": "application/json"})
            except BrokenPipeError:
                # Unsupported routes can send 403 and close after reading just
                # the headers. Still require the complete refusal below.
                if route == "/protected":
                    raise
            response = connection.getresponse()
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            reply = json.loads(response.read())
            self.assertEqual(response.status, 403 if "refused" in reply else 200)
            return reply
        finally:
            connection.close()

    @contextmanager
    def channels(self, env, path, *, enabled=True):
        with (start_process(env, "node", str(MODULE), "mcp") as mcp,
              start_process(env, "node", str(MODULE), "http") as http):
            init = self.rpc(mcp, "initialize", {"protocolVersion": "2024-11-05",
                                                "capabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}})
            self.assertEqual(init["protocolVersion"], "2024-11-05")
            mcp.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            mcp.stdin.flush()
            tools = self.rpc(mcp, "tools/list", {})["tools"]
            self.assertIn("snapshot", {tool["name"] for tool in tools})
            self.assertEqual("eval" in {tool["name"] for tool in tools}, not enabled)
            self.assertTrue(select.select([http.stdout], [], [], 10)[0], "HTTP adapter startup timed out")
            self.assertEqual(http.stdout.readline().strip(), "ready")
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            yield {
                "CLI": partial(self.cli, env),
                "JavaScript": partial(self.js, env),
                "job": partial(self.job, env),
                "MCP": partial(self.mcp, mcp),
                "HTTP": partial(self.http, path),
            }

    def test_waits_for_listen_after_bind(self):
        attempted = threading.Event()
        listening = threading.Event()

        class DelayedListener(socket.socket):
            def listen(self, backlog):
                # A bound Unix pathname can exist before any client can connect.
                attempted.wait(1)
                super().listen(backlog)
                listening.set()

        def read(env, _):
            attempted.set()
            self.assertTrue(listening.is_set(), "client ran between bind and listen")
            self.assertEqual(self.cli(env, "snapshot", {}), {"result": MARKER})

        transport = SimpleNamespace(AF_UNIX=socket.AF_UNIX, SOCK_STREAM=socket.SOCK_STREAM,
                                    socket=DelayedListener)
        with patch("gateway.socket", transport):
            self.run_fixture(read, disabled=True)

    def test_protected_delivery_and_refusal(self):
        def check(env, path):
            with self.channels(env, path) as clients:
                for name, call in clients.items():
                    with self.subTest(channel=name):
                        self.assertTrue(call("status", {})["result"]["enabled"])
                        snapshot = call("snapshot", {})
                        self.assertNotIn(MARKER, json.dumps(snapshot))
                        button = next(row for row in snapshot["result"] if row["role"] == "button")
                        self.assertEqual(button["name"], "Customer")
                        target = {"ref": button["ref"]}
                        self.assertEqual(call("text", target), {"result": "Customer"})
                        self.assertEqual(call("visible", target), {"result": True})
                        self.assertEqual(call("title", {}), {"result": "Demo"})
                        self.assertEqual(call("url", {}), {"result": "https://example.invalid/demo"})
                        dom = next(row for row in snapshot["result"] if row.get("name") == "Safe DOM")
                        self.assertEqual(call("html", {"ref": dom["ref"]}), {"result": "<p>Customer</p>"})
                        self.assertEqual(call("eval", {}), REFUSAL)
                        for unsupported in ("console", "errors", "network", "download", "artifact", "history"):
                            self.assertEqual(call(unsupported, {}), REFUSAL)
                        self.assert_image(call("screenshot", {}))
                        if name != "CLI":
                            self.assertEqual(call("snapshot", {"target": MARKER}), REFUSAL)
                            self.assertEqual(call("click", {"ref": ["snapshot"]}), REFUSAL)
                            self.assertEqual(call("click", {**target, "argv": ["eval", MARKER]}), REFUSAL)
                        self.assertEqual(call("click", target), {"result": {"clicked": True}})
                        self.assertEqual(call("click", target), REFUSAL)
                native_env = dict(env, AGENT_BROWSER_DASHBOARD="1",
                                  AGENT_BROWSER_DASHBOARD_BACKEND_ONLY="1")
                initialize = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                         "params": {"protocolVersion": "2024-11-05",
                                                    "capabilities": {}, "clientInfo": {"name": "raw", "version": "1"}}})
                for label, args, stdin, launch_env in (
                    ("native service", ["service", "status"], "", env),
                    ("native dashboard", [], "", native_env),
                    ("native MCP", ["mcp"], initialize + "\n", env),
                ):
                    with self.subTest(native_entrypoint=label):
                        run = subprocess.run(
                            [os.environ["P318_CLI"], *args], env=launch_env, input=stdin,
                            capture_output=True, text=True, timeout=10,
                        )
                        self.assertEqual(run.returncode, 1)
                        self.assertEqual(run.stdout, "")
                        self.assertEqual(run.stderr,
                                         "Sanitizer withheld this request. Check the supervised session.\n")

                for route in ("/api/command", "/api/screenshot", "/api/service/request"):
                    with self.subTest(adapter_route=route):
                        self.assertEqual(self.http(path, route=route), REFUSAL)

        self.run_fixture(check, live_fixture=True)

    def test_explicit_disabled_uses_ordinary_dispatch(self):
        def check(env, path):
            with self.channels(env, path, enabled=False) as clients:
                for name, call in clients.items():
                    with self.subTest(channel=name):
                        status = call("status", {})["result"]
                        self.assertFalse(status["enabled"])
                        self.assertFalse(status["connected"])
                        self.assertEqual(call("snapshot", {}), {"result": MARKER})
                self.assertEqual(self.http(path, route="/api/command"), REFUSAL)
            del env["AGENT_BROWSER_SANITIZER_SOCKET"]
            run = subprocess.run([os.environ["P318_CLI"], "--version"], env=env,
                                 capture_output=True, text=True, timeout=10)
            self.assertEqual(run.returncode, 0)
            self.assertIn("agent-browser", run.stdout)

        self.run_fixture(check, disabled=True)

    def test_owner_switch_changes_all_adapters_without_restarting_clients(self):
        arguments = {"expression": EXPRESSION}
        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            settings.change(SettingsChange("profile", "enabled", "demo"), source="cli")

            def check(env, path):
                with self.channels(env, path) as clients:
                    for enabled in (True, False, True):
                        settings.change(SettingsChange("master", "on" if enabled else "off"),
                                        source="dashboard")
                        for name, call in clients.items():
                            with self.subTest(enabled=enabled, channel=name):
                                self.assertEqual(call("status", {})["result"]["enabled"], enabled)
                                snapshot = call("snapshot", {})
                                if enabled:
                                    self.assertNotIn(MARKER, json.dumps(snapshot))
                                    self.assertIn("Public control", json.dumps(snapshot))
                                    self.assertEqual(call("eval", arguments), REFUSAL)
                                else:
                                    self.assertEqual(snapshot, {"result": MARKER})
                                    self.assertEqual(call("eval", arguments), {"result": MARKER})
                                    original = call("screenshot", {})["result"]["jpeg"]
                                    with Image.open(BytesIO(base64.b64decode(original, validate=True))) as image:
                                        red, green, blue = image.getpixel((240, 180))
                                        self.assertGreater(red, 230)
                                        self.assertLess(green + blue, 25)

            self.run_fixture(check, settings=settings, expected_clicks=None, live_fixture=True)

    def test_disconnected_protection_withholds(self):
        def check(env, path):
            with self.channels(env, path) as clients:
                for name, call in clients.items():
                    with self.subTest(channel=name):
                        status = call("status", {})["result"]
                        self.assertTrue(status["enabled"])
                        self.assertFalse(status["connected"])
                        self.assertEqual(status["protection"], "Unavailable · Blocked")
                        self.assertEqual(status["lastDelivery"], 10.5)
                        self.assertEqual(call("snapshot", {}), REFUSAL)

        self.run_fixture(check, disconnected=True)


if __name__ == "__main__":
    unittest.main()
