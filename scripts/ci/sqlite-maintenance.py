#!/usr/bin/env python3
"""Scheduled maintenance rehearsal with real Chrome and a synthetic Native owner.

Only the shared fixture's disposable, network-isolated runtime is modified.
Pass --bin and --chrome as absolute paths to reviewed executables.
"""
import fcntl
import json
import os
import signal
import socket
import stat
import subprocess
import sys
import threading
import time
from contextlib import contextmanager
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urljoin, urlparse
from urllib.request import Request, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "cli" / "tests"))
from disposable_handoff_expiry_public import DisposableExpiry
from profile_duplicate_public import main


def process_start_token(pid):
    boot_id = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    ticks = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[19]
    return f"linux:{boot_id}:{ticks}"


class Maintenance(DisposableExpiry):
    """Restart an active owner around first-access migration of synthetic legacy state."""

    owner_restart_signal = signal.SIGKILL

    def __init__(self, original, replacement):
        super().__init__(original, replacement)
        self.effect_started = threading.Event()
        self.release_effect = threading.Event()
        self.effect_count = 0

    def configure_environment(self, root, env):
        super().configure_environment(root, env)
        self.env = env

    def serve_page(self, handler):
        if handler.path != "/maintenance-effect":
            return False
        self.effect_count += 1
        self.effect_started.set()
        if not self.release_effect.wait(45):
            handler.send_error(504)
            return True
        handler.send_response(200)
        handler.send_header("Content-Type", "text/html")
        handler.end_headers()
        handler.wfile.write(b"<!doctype html><title>Maintenance bounded external effect</title>")
        return True

    @staticmethod
    @contextmanager
    def cutover_admission_fixture(state):
        lock_path = state.with_name("state.json.lock")
        holder_path = state.with_name("state.json.lock-holder.json")
        with lock_path.open("r+") as lock:
            deadline = time.monotonic() + 5
            while True:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    assert time.monotonic() < deadline, "fixture writer lock stayed occupied"
                    time.sleep(0.025)
            pid = os.getpid()
            start_token = process_start_token(pid)
            token = f"{pid}:{start_token}:sqlite-maintenance-fixture"
            lock.seek(0)
            lock.truncate()
            lock.write(token + "\n")
            lock.flush()
            holder_path.write_text(json.dumps(dict(
                schemaVersion="agent-browser.service-state-lock-holder.v1",
                holderToken=token, pid=pid, startToken=start_token,
                executableGeneration="synthetic-cutover-lock-owner",
                operation="sqlite_cutover", mode="exclusive", phase="holding",
                acquiredAtUnixMs=0, waitMs=0, holdElapsedMs=0,
            )))
            try:
                yield
            finally:
                holder_path.unlink()

    @staticmethod
    def check_maintenance(payload):
        assert payload["success"] is False, payload
        failure = payload["failure"]
        assert failure["code"] == "service_state_maintenance", failure
        assert failure["effectState"] == "no_effect", failure
        assert failure["retryDisposition"] == "retry_same_request", failure
        assert failure["recommendedAction"] == "retry_after_maintenance", failure

    def verify_admission(self, binary, state, rpc):
        def cli(*args):
            completed = subprocess.run(
                [binary, "--json", *args], env=self.env,
                capture_output=True, text=True, timeout=15,
            )
            return completed.returncode, json.loads(completed.stdout)

        code, stream = cli("stream", "enable")
        assert code == 0, stream
        url = f"http://127.0.0.1:{stream['data']['port']}"
        with self.cutover_admission_fixture(state):
            code, payload = cli("open", "http://127.0.0.1:1/maintenance-refusal")
            assert code != 0, payload
            self.check_maintenance(payload)
            result = rpc("tools/call", dict(name="browser_open", arguments=dict(
                taskKey="blocked-open", profileMode="disposable", serviceName="fixture",
                agentName="fixture", taskName="Admission test",
                url="http://127.0.0.1:1/maintenance-refusal",
            )))
            assert result["isError"], result
            self.check_maintenance(json.loads(result["content"][0]["text"]))
            request = Request(
                url + "/api/service/request", method="POST",
                data=json.dumps(dict(
                    action="tab_new", serviceName="fixture", agentName="fixture",
                    taskName="Admission test", params={"url": "about:blank"},
                )).encode(),
                headers={"Content-Type": "application/json"},
            )
            try:
                with urlopen(request, timeout=8) as response:
                    payload = json.load(response)
                    raise AssertionError(f"maintenance returned HTTP {response.status}: {payload}")
            except HTTPError as error:
                with error:
                    assert error.code == 503, error
                    self.check_maintenance(json.load(error))
            with urlopen(url + "/api/service/status?projection=rail", timeout=8) as response:
                assert response.status == 200 and json.load(response)["success"] is True
            sockets = Path(self.env["AGENT_BROWSER_SOCKET_DIR"])
            token = (sockets / "runtime-host.token").read_text().strip()
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                client.settimeout(8)
                client.connect(str(sockets / "runtime-host.sock"))
                with client.makefile("rw") as stream:
                    def dispatch(**command):
                        command["_agentBrowserAuthToken"] = token
                        stream.write(json.dumps(command) + "\n")
                        stream.flush()
                        return json.loads(stream.readline())
                    self.check_maintenance(dispatch(id="maintenance-native", action="navigate"))
                    assert dispatch(id="maintenance-status", action="worker_status")["success"] is True

    def exercise(self, root, request, rpc, call, restart_owner, browsers, requests):
        binary = Path(sys.argv[sys.argv.index("--binary") + 1])
        state = root / ".agent-browser/service/state.json"
        original = call("browser_open", request)
        task_id = original["taskId"]
        invite = call("browser_handoff", dict(taskId=task_id, interaction="view"))
        assert invite["operatorVisible"]["state"] == "ready", invite
        assert urlparse(invite["handoffUrl"]).path == "/remote-view/" + invite["handoffId"]
        identity = call("browser_continue", dict(taskId=task_id))
        assert identity["status"] == "observed" and identity["targetId"], identity
        ((pid, _),) = browsers()
        start_token = process_start_token(pid)
        self.verify_admission(binary, state, rpc)
        assert len(browsers()) == 1 and browsers()[0][0] == pid

        # Keep the initial candidate's SQLite files for diagnosis. Use the
        # registration of the already active fixture profile as legacy input
        # after the exact fixture owner stops. The browser runtime database
        # retains the original Chrome ownership evidence independently.
        retained = root / "pre-rehearsal-service-state"
        retained.mkdir(mode=0o700)
        profile = root / ".agent-browser/runtime-profiles/manual-fixture/user-data"
        assert (profile / "fixture-source-original-marker").read_bytes() == b"source-original"
        legacy = {
            "profiles": {
                "scheduled-fixture": {
                    "id": "scheduled-fixture",
                    "name": "Scheduled fixture",
                    "userDataDir": str(profile),
                    "targetServiceIds": ["legacy-maintenance-target"],
                    "authenticatedServiceIds": ["legacy-maintenance-target"],
                    "sharedServiceIds": ["fixture"],
                    "persistent": True,
                }
            }
        }
        legacy_bytes = (json.dumps(legacy) + "\n").encode()

        def publish_fixture_source():
            assert state.is_dir(), "expected exact candidate Service State"
            state.rename(retained / state.name)
            for name in ("state.json.transaction.json", "state.json.sqlite-cutover"):
                member = state.with_name(name)
                member.rename(retained / name)
            state.write_bytes(legacy_bytes)

        # A second MCP transport owns the original request. Hold the response
        # at the application boundary until the scheduled owner restart occurs.
        effect_url = urljoin(request["url"], "/maintenance-effect")
        operation_id = call("browser_command", dict(
            taskId=task_id, action="task_operation", params=dict(operation="new_request_id"),
        ))["requestId"]
        operation = dict(
            jsonrpc="2.0", id=2, method="tools/call", params=dict(
                name="browser_navigate", arguments=dict(
                    taskId=task_id, url=effect_url, requestId=operation_id,
                ),
            ),
        )
        initialization = dict(jsonrpc="2.0", id=1, method="initialize", params=dict(
            protocolVersion="2024-11-05", capabilities={},
            clientInfo=dict(name="sqlite-maintenance-fixture", version="1"),
        ))
        with (root / "interrupted-mcp.log").open("w") as log, subprocess.Popen(
            [binary, "mcp", "serve"], env=self.env, text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log,
        ) as transport:
            try:
                assert transport.stdin is not None and transport.stdout is not None
                for message in [initialization, dict(jsonrpc="2.0", method="notifications/initialized"), operation]:
                    transport.stdin.write(json.dumps(message) + "\n")
                transport.stdin.flush()
                assert self.effect_started.wait(15), "original action did not reach the fixture application"
                retired = restart_owner(publish_fixture_source)
                assert retired != pid, "fixture browser and owner must be different processes"
                assert self.effect_count == 1
                self.release_effect.set()
                transport.stdin.close()
                transport.stdin = None
                output, _ = transport.communicate(timeout=15)
                replies = [json.loads(line) for line in output.splitlines()]
                reply = next(row for row in replies if row.get("id") == 2)
                if "error" in reply:
                    failure = reply["error"]["data"]["failure"]
                else:
                    failure = json.loads(reply["result"]["content"][0]["text"])["failure"]
                assert failure["effectState"] == "effect_uncertain", failure
                assert failure["retryDisposition"] == "inspect_before_retry", failure
            finally:
                self.release_effect.set()
                if transport.poll() is None:
                    transport.terminate()
                    transport.wait(timeout=5)

        lookup = subprocess.run(
            [binary, "--json", "service", "profiles", "lookup", "--service-name", "fixture",
             "--login-id", "legacy-maintenance-target"],
            env=self.env, capture_output=True, text=True, timeout=20,
        )
        assert lookup.returncode == 0, lookup.stdout or lookup.stderr
        selected = json.loads(lookup.stdout)["data"]["selectedProfile"]
        assert selected["id"] == "scheduled-fixture", selected
        assert (state / "legacy/state.json").read_bytes() == legacy_bytes
        assert (state / "service.sqlite3").is_file()

        continued = call("browser_continue", dict(taskId=task_id))
        assert continued["status"] == "observed", continued
        for key in ["taskId", "profileId", "browserId", "tabId", "targetId"]:
            assert continued[key] == identity[key], key
        assert continued["url"] == effect_url, continued
        ((continued_pid, _),) = browsers()
        assert continued_pid == pid and process_start_token(continued_pid) == start_token
        reacquired = call("browser_open", request)
        assert reacquired["profileId"] == original["profileId"]
        assert reacquired["taskId"] == task_id
        renewed = call("browser_handoff", dict(taskId=task_id, interaction="view"))
        assert renewed["handoffId"] == invite["handoffId"], renewed
        assert renewed["handoffUrl"] == invite["handoffUrl"], renewed
        assert renewed["operatorVisible"]["state"] == "ready", renewed
        call("browser_navigate", dict(taskId=task_id, url=urljoin(request["url"], "/check-source")))
        assert any(row["path"] == "/check-source" and row["cookie"] == "initial" for row in requests)
        original_operation = call("browser_command", dict(
            taskId=task_id, action="task_operation",
            params=dict(requestId=operation_id),
        ))["operation"]
        assert original_operation["effectStatus"] == "uncertain", original_operation
        assert original_operation["retryAllowed"] is False, original_operation
        assert self.effect_count == 1, "uncertain action was dispatched twice"
        self.receipt = dict(
            passed=True, scope="synthetic maintenance rehearsal with real Chrome",
            originalExternalDispatches=1, interruptedOutcome=failure["effectState"],
            serviceSqliteSelected=True, legacyBytesRetained=True, sameBrowserProcess=True,
            sameTaskAndTarget=True, registeredProfileReacquired=True, profileCookiePreserved=True,
            sameNativeHandoffReady=True, retryableNoEffectClients=["cli", "mcp", "http", "native"],
        )


    def prepare_fixture_disposal(self, root):
        service = root / ".agent-browser/service"
        for archive in service.glob("migration-archive-*"):
            if archive.is_symlink() or not archive.is_dir():
                continue
            for directory, _, _ in os.walk(archive, followlinks=False):
                path = Path(directory)
                mode = path.stat(follow_symlinks=False)
                assert mode.st_uid == os.getuid() and stat.S_ISDIR(mode.st_mode)
                path.chmod(stat.S_IMODE(mode.st_mode) | stat.S_IWUSR, follow_symlinks=False)


def interrupted(signum, _frame):
    # Unwind the shared fixture's ownership-scoped cleanup on a gate timeout.
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupted)
    # The shared namespace worker already validates --binary. Expose --bin
    # here so candidate gates can use one spelling across fixtures.
    sys.argv = ["--binary" if arg == "--bin" else arg for arg in sys.argv]
    main(Maintenance, __file__)
