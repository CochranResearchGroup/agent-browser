"""Native daemon queue and public CLI evidence against a disposable Chromium page."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
from tempfile import TemporaryDirectory
from threading import Event, Thread
from time import monotonic
import unittest

from delegation import Binding
from gateway import Runtime
from scheduled import ScheduledWork
from settings import SettingsChange, SettingsStore


class NativeScheduledTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("P319_SCHEDULED_CLI"), "set the reviewed native binary")
    def test_native_queue_binds_policy_at_schedule_execution_and_readback(self):
        from test_protected import fixture

        binary = os.environ["P319_SCHEDULED_CLI"]
        with TemporaryDirectory(prefix="s55-", dir=os.environ.get(
                "P319_SCHEDULED_FIXTURE_ROOT")) as directory:
            root = Path(directory)
            broker_socket = root / "broker"
            settings = SettingsStore(root / "settings", "demo")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            ready, stop = Event(), Event()
            failures = []
            state = {"switch_at_execute": True, "switch_at_delivery": False,
                     "ordinary": 0, "agent_live": True}
            binding = Binding("demo", "agent", "task", "session:synthetic:1", "demo")

            class VerifyBoundary(ScheduledWork):
                def dispatch(self, request, deliver):
                    if state["switch_at_execute"] and request["operation"] == "execute":
                        state["switch_at_execute"] = False
                        settings.change(SettingsChange("global", "on"), source="cli")
                    if state["switch_at_delivery"] and request["operation"] == "retrieve":
                        state["switch_at_delivery"] = False
                        settings.change(SettingsChange("global", "on"), source="cli")
                    return super().dispatch(request, deliver)

            def browser():
                try:
                    with fixture(runtime=runtime) as (session, page, _):
                        def ordinary(argv):
                            state["ordinary"] += 1
                            if argv == ["snapshot"]:
                                return page.locator("button").inner_text()
                            if argv == ["eval", "6 * 7"]:
                                return page.evaluate(argv[1])
                            raise ValueError("unsupported fixture operation")

                        session.ordinary = ordinary
                        work = VerifyBoundary(
                            session, binding, authorize=lambda identity: (
                                identity == binding and state["agent_live"]
                            ))
                        work.serve(broker_socket, stop, ready=ready)
                        state["clicks"] = page.evaluate("window.calls")
                except BaseException as error:
                    failures.append(error)
                    ready.set()

            browser_thread = Thread(target=browser)
            browser_thread.start()
            try:
                self.assertTrue(ready.wait(15))
                if failures:
                    raise failures[0]
                worker_dir = root / "worker"
                worker_dir.mkdir(mode=0o700)
                token = secrets.token_hex(32)
                token_path = worker_dir / "session.token"
                token_path.touch(mode=0o600)
                token_path.write_text(token)
                environment = native_environment(root, worker_dir)
                with native_worker(binary, environment, broker_socket, token) as endpoint:
                    unknown = self.raw(endpoint, token, {
                        "id": "read-unbound", "action": "service_jobs", "jobId": "unbound-job",
                    })
                    self.assertEqual(unknown["error"], "sanitizer_scheduled_job_withheld")
                    response = self.client(binary, environment, "snapshot")
                    self.assertTrue(response["success"], response)
                    self.assertIn("Customer", response["data"]["snapshot"])
                    self.assertNotIn("MarkerABC", json.dumps(response))
                    job_id = response["id"]
                    ref, = [key for key, value in response["data"]["refs"].items()
                            if value["role"] == "button"]
                    self.assertTrue(self.client(binary, environment, "click", "@" + ref)["success"])
                    self.assertTrue(self.client(binary, environment, "service", "jobs", "--id",
                                                job_id)["success"])
                    self.assertFalse(self.client(binary, environment, "eval", "6 * 7")["success"])
                    forged = self.raw(endpoint, token,
                                      {"id": "unbound", "action": "click", "selector": "@" + ref,
                                       "profileId": "another-profile"})
                    self.assertFalse(forged["success"])

                    settings.change(SettingsChange("global", "off"), source="cli")
                    self.assertFalse(self.client(binary, environment, "service", "jobs", "--id",
                                                 job_id)["success"])
                    off = self.client(binary, environment, "snapshot")
                    self.assertEqual(off["data"]["snapshot"], "MarkerABC")
                    self.assertEqual(self.client(binary, environment, "eval", "6 * 7")["data"],
                                     {"result": 42})
                    state["switch_at_delivery"] = True
                    fenced = self.client(binary, environment, "snapshot")
                    self.assertFalse(fenced["success"])
                    self.assertNotIn("MarkerABC", json.dumps(fenced))
                    self.assertFalse(self.client(binary, environment, "service", "jobs", "--id",
                                                 off["id"])["success"])
                    state["agent_live"] = False
                    self.assertFalse(self.client(binary, environment, "snapshot")["success"])
                    state["agent_live"] = True

                with native_worker(binary, environment, broker_socket, token) as endpoint:
                    self.assertFalse(self.client(binary, environment, "service", "jobs", "--id",
                                                 job_id)["success"])
                    duplicate = self.raw(endpoint, token, {"id": job_id, "action": "snapshot"})
                    self.assertFalse(duplicate["success"])
                self.assertFalse(self.client(binary, environment, "snapshot")["success"])
                persisted = root / "home" / ".agent-browser" / "service"
                state_files = [path for path in persisted.rglob("*") if path.is_file()]
                self.assertTrue(state_files)
                for path in state_files:
                    contents = path.read_bytes()
                    self.assertNotIn(b"MarkerABC", contents)
                    self.assertNotIn(b"Customer", contents)
            finally:
                stop.set()
                browser_thread.join(35)
            self.assertFalse(browser_thread.is_alive())
            if failures:
                raise failures[0]
            self.assertEqual(state["clicks"], 1)
            self.assertEqual(state["ordinary"], 3)

    @unittest.skipUnless(os.environ.get("P319_SCHEDULED_CLI"), "set the reviewed native binary")
    def test_cli_cannot_dispatch_page_action_to_ordinary_replacement(self):
        binary = os.environ["P319_SCHEDULED_CLI"]
        with TemporaryDirectory(prefix="s55-", dir=os.environ.get(
                "P319_SCHEDULED_FIXTURE_ROOT")) as directory:
            root = Path(directory)
            worker_dir = root / "worker"
            worker_dir.mkdir(mode=0o700)
            token_path = worker_dir / "session.token"
            token_path.touch(mode=0o600)
            token_path.write_text(secrets.token_hex(32))
            env = native_environment(root, worker_dir)
            path = worker_dir / "session.sock"
            seen = []
            with socket.socket(socket.AF_UNIX) as listener:
                listener.bind(str(path))
                listener.listen()
                listener.settimeout(10)
                path.chmod(0o600)

                def ordinary_status():
                    connection, _ = listener.accept()
                    with connection, connection.makefile("rb") as source:
                        request = json.loads(source.readline())
                        seen.append((request["action"], request["scheduledRequest"]["action"]))
                        response = {"id": request["id"], "success": True,
                                    "data": {"worker_state": "Ready"}}
                        connection.sendall(json.dumps(response).encode() + b"\n")

                worker = Thread(target=ordinary_status)
                worker.start()
                try:
                    response = self.client(binary, env, "snapshot")
                    self.assertEqual(response["error"], "sanitizer_scheduled_job_withheld")
                finally:
                    worker.join(15)
            self.assertEqual(seen, [("worker_status", "snapshot")])

    def client(self, binary, env, *args):
        result = subprocess.run([binary, "--json", *args], env=env | {
            "AGENT_BROWSER_SANITIZER_JOB_CLIENT": "session",
        }, capture_output=True, text=True, timeout=45)
        self.assertTrue(result.stdout, result.stderr)
        response = json.loads(result.stdout)
        self.assertEqual(result.returncode, 0 if response["success"] else 1)
        return response

    def raw(self, endpoint, token, command):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(25)
            client.connect(endpoint)
            command = command | {"_agentBrowserAuthToken": token}
            client.sendall(json.dumps(command).encode() + b"\n")
            with client.makefile("rb") as source:
                return json.loads(source.readline())


def native_environment(root, worker_dir):
    env = {"PATH": os.environ["PATH"], "AGENT_BROWSER_SOCKET_DIR": str(worker_dir),
           "AGENT_BROWSER_RUNTIME_HOST": "0", "HOME": str(root / "home")}
    (root / "home").mkdir(mode=0o700)
    for kind in ("CACHE", "CONFIG", "DATA", "STATE", "RUNTIME"):
        path = root / kind.lower()
        path.mkdir(mode=0o700)
        env[f"XDG_{kind}_HOME" if kind != "RUNTIME" else "XDG_RUNTIME_DIR"] = str(path)
    return env


@contextmanager
def native_worker(binary, env, broker, token):
    child = subprocess.Popen([binary], env=env | {
        "AGENT_BROWSER_RUNTIME_HOST_PROCESS": "1",
        "AGENT_BROWSER_SESSION": "session",
        "AGENT_BROWSER_SANITIZER_JOB_SOCKET": str(broker),
        "AGENT_BROWSER_SANITIZER_JOB_BINDING": "session:synthetic:1",
        "AGENT_BROWSER_DAEMON_AUTH_TOKEN": token,
    }, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    endpoint = Path(env["AGENT_BROWSER_SOCKET_DIR"]) / "session.sock"
    try:
        deadline = monotonic() + 15
        while not endpoint.is_socket():
            if child.poll() is not None:
                raise RuntimeError(child.communicate()[1])
            if monotonic() >= deadline:
                raise TimeoutError("scheduled native worker did not bind")
            Event().wait(0.02)
        yield str(endpoint)
    finally:
        if child.poll() is None:
            child.terminate()
        try:
            child.communicate(timeout=45)
        except subprocess.TimeoutExpired:
            child.kill()
            child.communicate(timeout=5)
            raise
