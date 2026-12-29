"""Exercise host setup through the private owner and shared broker boundaries."""

from contextlib import contextmanager
from concurrent.futures import ThreadPoolExecutor
from functools import partial
import json
import os
import socket
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
import time
import unittest

from gateway import Runtime, Session
from host_setup import host_setup_diagnostics
from operator_status import OperatorSettings, OperatorSetup
from settings import SettingsChange, SettingsStore


OWNER = "fixture-owner"
ASBA = "fixture-asba"
REVISION = "0fdb29404f144832a261e99e66e126bd28186e0d"
NOW = "2026-01-01T00:00:00Z"


class HostSetup(unittest.TestCase):
    def setUp(self):
        # Keep the discovery socket within the Unix path limit even in deep CI workspaces.
        directory = TemporaryDirectory(prefix="su-", dir="/tmp")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.path = self.root / "inventory.json"
        self.editor = str(self.root / "m")
        self.production = str(self.root / "p")
        self.document = {
            "schema": "agent-browser.sanitizer-inventory.v1",
            "owner": OWNER,
            "generation": 1,
            "asbaApplication": ASBA,
            "consumers": [{"name": ASBA, "protocols": [1]}],
            "active": {
                "revision": REVISION, "protocol": 1,
                "editorSocket": self.editor, "serviceUid": os.getuid(),
            },
            "previous": None,
        }
        self.setup = OperatorSetup(
            OWNER, host_setup_diagnostics(OWNER, inventory_path=self.path),
            integration_enabled=lambda: True,
        )

    def write_inventory(self):
        candidate = self.path.with_suffix(".tmp")
        fd = os.open(candidate, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as stream:
            json.dump(self.document, stream)
        candidate.replace(self.path)

    def status(self):
        return self.setup.command({"owner": OWNER, "action": "setup"})["result"]

    def test_authenticated_diagnostics_observe_two_consumers_of_one_broker(self):
        from sanitizer.asba import ObservationAdapter
        from sanitizer.delivery import Identity
        from sanitizer.local import serve_local
        from sanitizer_client import redeem
        from sanitizer_editor import Client

        self.write_inventory()
        operator = Identity("human", OWNER, "editor", "fixture-editor")
        editor = Client(self.editor, os.getuid(), OWNER)

        def read_time():
            return {"bound": "finite", "estimate": {"earliest_utc": NOW, "latest_utc": NOW}}

        with serve_local(
            self.root / "store", agent_path=str(self.root / "d"),
            production_agent_path=self.production, editor_path=self.editor,
            key=bytes(32), get_time=read_time, notify=lambda _: None,
            authenticate=lambda _pid, uid, _gid: operator if uid == os.getuid() else None,
        ) as development:
            broker = development.production
            broker.register_application(OWNER, ASBA, name="Fixture ASBA", contexts=("browser",))
            disconnected = self.status()
            self.assertEqual(disconnected["installation"], "compatible")
            self.assertEqual(disconnected["registration"], "registered")
            self.assertEqual(disconnected["connectivity"], "disconnected")
            self.assertIsNone(disconnected["lastProtectedDelivery"])

            lists = [{"name": "Synthetic", "rules": [{"search": "original", "replace": "filtered"}]}]
            draft = editor("save", revision=None, lists=lists)
            editor("activate", revision=draft["revision"], environment="production")

            asba = Identity("agent", OWNER, ASBA, "fixture-asba")
            adapter = ObservationAdapter(
                partial(broker.capture, Identity("host", *asba.binding)),
                partial(redeem, self.production, broker.grant(asba)),
            )
            self.assertEqual(adapter.text("private", "original"), "filtered")
            self.assertIsNone(self.status()["lastProtectedDelivery"])

            browser = Identity("agent", OWNER, "agent-browser", "fixture-browser")
            browser_grant = broker.grant(browser)
            connected = self.status()
            self.assertEqual(connected["connectivity"], "connected")
            self.assertIsNone(connected["lastProtectedDelivery"])
            observation = broker.capture(Identity("host", *browser.binding), "original")
            self.assertEqual(redeem(self.production, browser_grant, observation), "filtered")
            self.assertEqual(self.status()["lastProtectedDelivery"], 1767225600)

            production_socket = self.production

            class BrowserHost:
                def connected(self):
                    return True

                def dispatch(self, _argv):
                    original = broker.capture(Identity("host", *browser.binding), "original")
                    return redeem(production_socket, browser_grant, original)

            settings = SettingsStore(self.root / "browser-policy", OWNER, clock=lambda: (100, 101))
            controls = OperatorSettings(settings, profiles=("fixture-profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            browser_session = Session("fixture-profile", lambda _: "original", host=BrowserHost(),
                                      runtime=Runtime(isolated=lambda: True, settings=settings))
            self.assertEqual(browser_session.command(["snapshot"]), {"result": "filtered"})
            suspended = controls.suspend_global(60, source="cli")["result"]["globalSuspension"]
            self.assertEqual(browser_session.command(["snapshot"]), {"result": "original"})
            self.assertEqual(adapter.text("private", "original"), "filtered")
            controls.revoke_override(suspended["id"])
            self.assertEqual(browser_session.command(["snapshot"]), {"result": "filtered"})

            with self.operator_worker(inventory=True):
                with socket.socket(socket.AF_UNIX) as client:
                    client.settimeout(3)
                    client.connect(str(self.root / "agent-browser-sanitizer-status.sock"))
                    with client.makefile("rb") as source:
                        self.assertEqual(source.read(64), b"compatible\n")

        self.assertEqual(self.status()["installation"], "unreachable")

    @contextmanager
    def operator_worker(self, *, inventory=False, abrupt=False, runtime=None):
        runtime = self.root if runtime is None else runtime
        operator_socket = runtime / "dashboard"
        flags = [] if inventory else ["-E", "-S"]
        command = [
            sys.executable, *flags, str(Path(__file__).with_name("host_setup.py")),
            "--owner", OWNER, "--operator-socket", str(operator_socket),
            "--settings", str(self.root / "settings.db"), "--profile", "fixture-profile",
        ]
        if inventory:
            command.extend(("--inventory", str(self.path)))

        def request(**fields):
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(3)
                connection.connect(str(operator_socket))
                connection.sendall(json.dumps({"owner": OWNER, **fields}).encode() + b"\n")
                with connection.makefile("rb") as source:
                    return json.loads(source.readline())

        env = {**os.environ, "XDG_RUNTIME_DIR": str(runtime)}
        with subprocess.Popen(command, stderr=subprocess.PIPE, env=env) as worker:
            try:
                for _ in range(100):
                    try:
                        # The kernel can queue connections before discovery
                        # starts. The worker serves settings only after both
                        # listeners are ready.
                        self.assertIn("result", request(action="settings"))
                        break
                    except (FileNotFoundError, ConnectionRefusedError):
                        if worker.poll() is not None:
                            self.fail(f"settings worker exited before listening: {worker.stderr.read().decode()}")
                        time.sleep(0.02)
                else:
                    self.fail("settings worker failed to listen")
                yield request
            finally:
                if worker.poll() is None:
                    if abrupt:
                        worker.kill()
                    else:
                        worker.terminate()
                _, stderr = worker.communicate(timeout=5)
            self.assertEqual(worker.returncode, -9 if abrupt else 0, stderr.decode())
        self.assertEqual(operator_socket.exists(), abrupt)

    def test_discovery_exposes_only_installation_and_tracks_inventory(self):
        endpoint = self.root / "agent-browser-sanitizer-status.sock"

        def installation():
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(3)
                connection.connect(str(endpoint))
                with connection.makefile("rb") as source:
                    return source.read(64)

        with self.operator_worker(inventory=True):
            self.assertEqual(installation(), b"unreachable\n")
            self.document["active"]["protocol"] = 2
            self.write_inventory()
            self.assertEqual(installation(), b"incompatible\n")
            self.document["active"] = None
            self.write_inventory()
            self.assertEqual(installation(), b"absent\n")
        self.assertFalse(endpoint.exists())

    @unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
    def test_ordinary_clients_discover_before_open(self):
        binary = os.environ["P319_CLI"]
        env = {"PATH": os.environ["PATH"], "HOME": str(self.root),
               "XDG_RUNTIME_DIR": str(self.root)}
        query = dict(jsonrpc="2.0", id=1, method="tools/call",
                     params=dict(name="browser_discover", arguments=dict(category="sanitizer")))
        self.document["active"] = None
        self.write_inventory()
        with self.operator_worker(inventory=True):
            cli = subprocess.run([binary, "sanitizer", "status"], env=env, text=True,
                                 capture_output=True, check=True, timeout=20)
            status = json.loads(cli.stdout)["result"]
            for args in (["--json", "sanitizer", "status"], ["sanitizer", "status", "--json"]):
                with self.subTest(args=args):
                    machine = subprocess.run([binary, *args], env=env, text=True,
                                             capture_output=True, check=True, timeout=20)
                    self.assertEqual(json.loads(machine.stdout), {"result": status})
            self.assertEqual(status["installation"], "absent")
            self.assertEqual(status["effectivePolicy"], "unresolved")
            self.assertEqual(set(status), {"installation", "effectivePolicy", "guidance"})
            mcp = subprocess.run([binary, "mcp", "serve"], env=env, text=True,
                                 input=json.dumps(query) + "\n", capture_output=True,
                                 check=True, timeout=60)
            payload = json.loads(mcp.stdout)["result"]["content"][0]["text"]
            self.assertEqual(json.loads(payload)["data"], status)

    def test_standalone_settings_work_without_a_browser_or_sanitizer_packages(self):
        with self.operator_worker() as request:
            setup = request(action="setup")["result"]
            self.assertEqual((setup["installation"], setup["integrationEnabled"]),
                             ("unconfigured", False))
            self.assertEqual(request(owner="other-owner", action="setup"), {"refused": True})
            before = request(action="settings")["result"]
            profile = request(action="settings", setting="profile", value="enabled",
                              profile="fixture-profile", revision=before["revision"])["result"]
            self.assertTrue(profile["profiles"]["fixture-profile"]["effectiveEnabled"])
            self.assertTrue(request(action="setup")["result"]["integrationEnabled"])
            off = request(action="settings", setting="master", value="off",
                          revision=profile["revision"])["result"]
            self.assertFalse(off["profiles"]["fixture-profile"]["effectiveEnabled"])
            self.assertFalse(request(action="setup")["result"]["integrationEnabled"])
        with self.operator_worker() as request:
            self.assertEqual(request(action="settings")["result"], off)

    def test_abrupt_restart_recovers_offline_settings_and_both_listeners(self):
        with self.operator_worker(abrupt=True) as request:
            self.assertFalse(request(action="settings")["result"]["globalEnabled"])
            enabled = request(action="settings", setting="profile", value="enabled",
                              profile="fixture-profile", revision=0)["result"]
            off = request(action="settings", setting="master", value="off",
                          revision=enabled["revision"])["result"]
        discovery = self.root / "agent-browser-sanitizer-status.sock"
        self.assertTrue(discovery.is_socket())

        with self.operator_worker() as request:
            self.assertEqual(request(action="settings")["result"], off)
            self.assertEqual(off["profiles"]["fixture-profile"],
                             {"configured": "enabled", "effectiveEnabled": False})
            self.assertEqual(request(action="setup")["result"]["installation"], "unconfigured")
            with socket.socket(socket.AF_UNIX) as connection:
                connection.settimeout(3)
                connection.connect(str(discovery))
                with connection.makefile("rb") as source:
                    self.assertEqual(source.read(64), b"unconfigured\n")
            on = request(action="settings", setting="master", value="on",
                         revision=off["revision"])["result"]
            self.assertEqual(on["profiles"]["fixture-profile"],
                             {"configured": "enabled", "effectiveEnabled": True})

    def test_fresh_runtime_directory_restores_the_same_owner_preferences(self):
        def change(request, initial, setting, value, profile=None):
            fields = dict(action="settings", setting=setting, value=value, revision=initial["revision"])
            if profile is not None:
                fields["profile"] = profile
            return request(**fields)["result"]

        with self.operator_worker() as request:
            initial = request(action="settings")["result"]
            self.assertFalse(initial["globalEnabled"])
            disabled = change(request, initial, "profile", "disabled", "fixture-profile")
            default_on = change(request, disabled, "global", "on")
            off = change(request, default_on, "master", "off")

        # A boot allocates new transient sockets but mounts the same persistent state.
        fresh_runtime = self.root / "next-boot"
        fresh_runtime.mkdir(mode=0o700)
        with self.operator_worker(runtime=fresh_runtime) as request:
            self.assertEqual(request(action="settings")["result"], off)
            on = change(request, off, "master", "on")
            self.assertEqual((on["masterEnabled"], on["globalEnabled"]), (True, True))
            self.assertEqual(on["profiles"]["fixture-profile"],
                             {"configured": "disabled", "effectiveEnabled": False})
            inherited = change(request, on, "profile", "inherit", "fixture-profile")
            self.assertEqual(inherited["profiles"]["fixture-profile"],
                             {"configured": "inherit", "effectiveEnabled": True})

    def test_worker_leaves_live_and_non_socket_paths_in_place(self):
        path = self.root / "dashboard"
        command = [
            sys.executable, "-E", "-S", str(Path(__file__).with_name("host_setup.py")),
            "--owner", OWNER, "--operator-socket", str(path),
            "--settings", str(self.root / "settings.db"),
        ]
        env = {**os.environ, "XDG_RUNTIME_DIR": str(self.root)}

        def invoke():
            before = path.lstat()
            result = subprocess.run(command, env=env, capture_output=True, timeout=5)
            self.assertNotEqual(result.returncode, 0, result.stderr.decode())
            self.assertEqual(path.lstat().st_ino, before.st_ino)
            return result.stderr

        with self.operator_worker() as request:
            self.assertIn(b"operator listener already active", invoke())
            self.assertFalse(request(action="settings")["result"]["globalEnabled"])

        # A worker from an older generation does not hold the new lock.
        with socket.socket(socket.AF_UNIX) as previous:
            previous.bind(str(path))
            previous.listen(1)
            self.assertIn(b"operator listener already active", invoke())
        path.unlink()

        path.write_text("unrelated")
        self.assertIn(b"operator listener path must be an owned Unix socket", invoke())
        self.assertEqual(path.read_text(), "unrelated")

    def test_offline_settings_complete_while_management_is_stalled(self):
        from sanitizer.delivery import Identity
        from sanitizer.local import serve_local

        self.write_inventory()
        entered, release = Event(), Event()

        def authenticate(*_):
            entered.set()
            release.wait(timeout=5)
            return Identity("human", OWNER, "editor", "fixture-editor")

        with serve_local(
            self.root / "store", agent_path=str(self.root / "d"),
            production_agent_path=self.production, editor_path=self.editor,
            key=bytes(32), get_time=lambda: None, notify=lambda _: None,
            authenticate=authenticate,
        ), self.operator_worker(inventory=True) as request, ThreadPoolExecutor(1) as executor:
            pending = executor.submit(request, action="setup")
            try:
                self.assertTrue(entered.wait(timeout=2), "worker did not contact management")
                before = request(action="settings")["result"]
                off = request(action="settings", setting="master", value="off",
                              revision=before["revision"])["result"]
                self.assertFalse(off["masterEnabled"])
                self.assertFalse(pending.done())
            finally:
                release.set()
            self.assertEqual(pending.result(timeout=2)["result"]["installation"], "compatible")
        with self.operator_worker(inventory=True) as request:
            self.assertEqual(request(action="setup")["result"]["installation"], "unreachable")
            self.assertFalse(request(action="settings")["result"]["masterEnabled"])

    def test_inventory_absence_requires_verified_owner_state(self):
        self.assertEqual(self.status()["installation"], "unreachable")
        self.document["active"] = None
        self.write_inventory()
        self.assertEqual(self.status()["installation"], "absent")

        self.path.chmod(0o644)
        self.assertEqual(self.status()["installation"], "unreachable")
        self.path.chmod(0o600)
        approved = self.path.with_name("other.json")
        self.path.rename(approved)
        self.path.symlink_to(approved)
        self.assertEqual(self.status()["installation"], "unreachable")

        self.document["owner"] = "other-owner"
        self.write_inventory()
        self.assertEqual(self.status()["installation"], "unreachable")
        self.path.write_text('{"active":null}')
        self.assertEqual(self.status()["installation"], "unreachable")

    def test_preserves_incompatibility_and_rejects_unrelated_deployments(self):
        self.document["active"]["protocol"] = 2
        self.write_inventory()
        self.assertEqual(self.status()["installation"], "incompatible")

        self.document["active"]["protocol"] = 1
        self.document["consumers"].append({"name": "peer", "protocols": [2]})
        self.write_inventory()
        self.assertEqual(self.status()["installation"], "incompatible")

        self.document["consumers"] = [{"name": "peer", "protocols": [1]}]
        self.write_inventory()
        self.assertEqual(self.status()["installation"], "unconfigured")

    def test_changes_during_management_read_discard_the_response(self):
        from sanitizer.delivery import Identity
        from sanitizer.local import serve_local

        self.write_inventory()
        self.first_read = True

        def authenticate(*_):
            if self.first_read:
                self.first_read = False
                self.document["generation"] += 1
                self.write_inventory()
            return Identity("human", OWNER, "editor", "fixture-editor")

        with serve_local(
            self.root / "store", agent_path=str(self.root / "d"),
            production_agent_path=self.production, editor_path=self.editor,
            key=bytes(32), get_time=lambda: None, notify=lambda _: None,
            authenticate=authenticate,
        ):
            changed = self.status()
            self.assertEqual(changed["installation"], "changed")
            self.assertEqual(changed["registration"], "unknown")
            self.assertEqual(self.status()["installation"], "compatible")
