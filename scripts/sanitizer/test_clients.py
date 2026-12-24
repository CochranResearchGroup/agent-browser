"""Exercise protected client bytes on one synthetic Chromium fixture."""
from contextlib import ExitStack, contextmanager
from functools import partial
import http.client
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

from gateway import Policy, serve
from test_protected import fixture

MODULE = Path(__file__).resolve().with_name("protected-client.mjs")
REFUSAL = {"refused": True}
MARKER = "MarkerABC"


class UnixHTTP(http.client.HTTPConnection):
    def __init__(self, path):
        super().__init__("localhost", timeout=40)
        self.path = path

    def connect(self):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(self.timeout)
        self.sock.connect(str(self.path))


@contextmanager
def start_node(env, adapter):
    process = subprocess.Popen(
        ["node", str(MODULE), adapter],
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
    def run_fixture(self, check, *, disabled=False, disconnected=False):
        available = True
        with (
            fixture(processing_available=lambda: available) as (session, page, broker),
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
            if disabled:
                def ordinary(argv):
                    if argv != ["snapshot"]:
                        raise ValueError()
                    return page.locator("button").inner_text()

                session.ordinary = ordinary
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
            self.assertEqual(page.evaluate("window.calls"), None if disabled or disconnected else 5)

    def cli(self, env, command, params):
        args = {
            "snapshot": ["snapshot"],
            "title": ["get", "title"],
            "text": ["get", "text", params.get("ref", "")],
            "visible": ["is", "visible", params.get("ref", "")],
            "click": ["click", params.get("ref", "")],
            "eval": ["eval", MARKER],
            "status": ["sanitizer", "status"],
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
        self.assertEqual(result.get("isError", False), reply == REFUSAL)
        return reply

    def rpc(self, process, method, params):
        process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": method,
                                        "params": params}) + "\n")
        process.stdin.flush()
        self.assertTrue(select.select([process.stdout], [], [], 40)[0], "MCP response timed out")
        line = process.stdout.readline()
        self.assertTrue(line, "MCP server closed without a response")
        reply = json.loads(line)
        self.assertEqual(reply["id"], 1)
        return reply["result"]

    def http(self, path, command=None, params=None, *, route="/protected"):
        connection = UnixHTTP(path)
        try:
            data = {"operation": command, "arguments": params} if command else {"action": "snapshot"}
            connection.request("POST", route, body=json.dumps(data),
                               headers={"Content-Type": "application/json"})
            response = connection.getresponse()
            self.assertEqual(response.getheader("Cache-Control"), "no-store")
            reply = json.loads(response.read())
            self.assertEqual(response.status, 403 if reply == REFUSAL else 200)
            return reply
        finally:
            connection.close()

    @contextmanager
    def channels(self, env, path):
        with start_node(env, "mcp") as mcp, start_node(env, "http") as http:
            init = self.rpc(mcp, "initialize", {"protocolVersion": "2024-11-05",
                                                "capabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}})
            self.assertEqual(init["protocolVersion"], "2024-11-05")
            mcp.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            mcp.stdin.flush()
            tools = self.rpc(mcp, "tools/list", {})["tools"]
            self.assertIn("snapshot", {tool["name"] for tool in tools})
            self.assertNotIn("eval", {tool["name"] for tool in tools})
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
                        self.assertEqual(call("eval", {}), REFUSAL)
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

        self.run_fixture(check)

    def test_explicit_disabled_uses_ordinary_dispatch(self):
        def check(env, path):
            with self.channels(env, path) as clients:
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
