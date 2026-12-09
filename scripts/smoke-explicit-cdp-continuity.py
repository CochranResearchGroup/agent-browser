"""Exercise CLI connect and the next page read against a disposable Chrome."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile
import time
from urllib.request import urlopen


def await_file(path, process):
    deadline = time.monotonic() + 30
    while not path.exists():
        if process.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError(f"Fixture did not publish {path.name}")
        time.sleep(0.05)


def stop(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def run(cli, chrome, new_tab, foreign_tab, observed_tab, switch_endpoint):
    with tempfile.TemporaryDirectory(prefix="ab-connect-") as directory:
        root = Path(directory)
        sockets = root / "sockets"
        sockets.mkdir()
        state = root / ".agent-browser/service/state.json"
        state.parent.mkdir(parents=True)
        session = "external-connect-fixture"
        state.write_text(json.dumps({
            "sessions": {session: {"id": session, "profileId": "old-profile"}},
            "profiles": {"old-profile": {"id": "old-profile", "accessPolicy": {
                "profileId": "old-profile", "defaultPermissions": []
            }}},
        }))
        env = {k: v for k, v in os.environ.items() if not k.startswith("AGENT_BROWSER_")}
        env.update(HOME=directory, XDG_CONFIG_HOME=str(root / "config"),
                   AGENT_BROWSER_HOME=str(state.parent.parent), AGENT_BROWSER_SOCKET_DIR=str(sockets),
                   AGENT_BROWSER_RUNTIME_HOST="1", AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY="disabled",
                   AGENT_BROWSER_SESSION_SUPERVISOR_ROOT=str(root / "supervisor"),
                   AGENT_BROWSER_EXECUTABLE_PATH=chrome, AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS="0")
        manifests = root / "supervisor/manifests"
        manifests.mkdir(parents=True)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        with open(cli, "rb") as executable:
            digest = hashlib.file_digest(executable, "sha256").hexdigest()
        (manifests / (session + ".json")).write_text(json.dumps({
            "schemaVersion": "agent-browser.session-supervisor.v1", "session": session,
            "executablePath": cli, "executableSha256": digest, "streamPort": port,
            "provenance": {"packageVersion": "0.28.0", "installedAt": "2026-12-08T00:00:00Z",
                           "installedBy": "isolated external connection regression"},
        }))
        token = sockets / "runtime-host.token"
        token.write_text(os.urandom(32).hex())
        token.chmod(0o600)
        env["AGENT_BROWSER_DAEMON_AUTH_TOKEN"] = token.read_text()
        profile = root / "chrome"
        with (root / "fixture.log").open("w") as log:
            browser = subprocess.Popen([chrome, "--headless", "--disable-background-networking",
                                        "--no-first-run", "--remote-debugging-port=0",
                                        "--user-data-dir=" + str(profile),
                                        "data:text/html,<title>explicit endpoint fixture</title><button onclick=document.title='clicked'>original page marker</button>"],
                                       env=env, stdout=log, stderr=log, start_new_session=True)
            try:
                port_file = profile / "DevToolsActivePort"
                await_file(port_file, browser)
                host = subprocess.Popen([cli], env=dict(env, AGENT_BROWSER_RUNTIME_HOST_PROCESS="1",
                                                        AGENT_BROWSER_SESSION="runtime-host"),
                                        stdout=log, stderr=log, start_new_session=True)
                try:
                    await_file(sockets / "runtime-host.sock", host)
                    endpoint = "http://127.0.0.1:" + port_file.read_text().splitlines()[0]
                    def command(*args):
                        result = subprocess.run([cli, "--session", session, "--json", *args],
                                                env=env, capture_output=True, text=True, timeout=45)
                        reply = json.loads(result.stdout)
                        if result.returncode or not reply["success"]:
                            raise RuntimeError(f"{args[0]} failed: {reply.get('error')}")
                        return reply["data"]
                    def page_targets():
                        with urlopen(endpoint + "/json/list", timeout=5) as response:
                            return {page["id"]: page["title"] for page in json.load(response)
                                    if page["type"] == "page"}

                    original = page_targets()
                    deadline = time.monotonic() + 10
                    while "explicit endpoint fixture" not in original.values():
                        if time.monotonic() >= deadline:
                            raise RuntimeError("Chrome did not display its initial fixture page")
                        time.sleep(0.05)
                        original = page_targets()
                    if foreign_tab or observed_tab:
                        target = next(iter(original))
                        tab_id = "target:" + target
                        data = json.loads(state.read_text())
                        data["tabs"] = {tab_id: {"id": tab_id, "targetId": target,
                            "browserId": "session:other" if foreign_tab else "session:" + session,
                            "ownerSessionId": "other" if foreign_tab else None}}
                        state.write_text(json.dumps(data))
                    command("connect", endpoint)
                    assert page_targets() == original
                    if switch_endpoint:
                        second_profile = root / "second-chrome"
                        second = subprocess.Popen([chrome, "--headless", "--no-first-run",
                            "--remote-debugging-port=0", "--user-data-dir=" + str(second_profile),
                            "data:text/html,<title>second browser</title><button>second marker</button>"],
                            env=env, stdout=log, stderr=log, start_new_session=True)
                        try:
                            port_file = second_profile / "DevToolsActivePort"
                            await_file(port_file, second)
                            command("connect", port_file.read_text().splitlines()[0])
                            assert "second marker" in command("snapshot")["snapshot"], "still attached to first browser"
                            assert page_targets() == original, "first browser changed during switch"
                        finally:
                            stop(second)
                        return
                    if foreign_tab:
                        try:
                            command("click", "button")
                        except RuntimeError as error:
                            if "service_tab_target_unproven" not in str(error):
                                raise
                        else:
                            raise AssertionError("A click reached another session's tab")
                        assert page_targets() == original
                        assert json.loads(state.read_text())["tabs"][tab_id]["ownerSessionId"] == "other"
                        return
                    expected_title = "explicit endpoint fixture"
                    marker = "original page marker"
                    if new_tab:
                        expected_title = "new tab owned by fixture"
                        marker = "created page marker"
                        created = command("tab", "new", f"data:text/html,<title>{expected_title}</title><button onclick=document.title='clicked'>{marker}</button>")
                        targets = page_targets()
                        assert targets == {**original, created["targetId"]: expected_title}
                        assert created["targetId"] not in original
                    assert marker in command("snapshot")["snapshot"]
                    assert command("get", "title")["title"] == expected_title
                    command("click", "button")
                    assert "clicked" in page_targets().values()
                finally:
                    stop(host)
            finally:
                stop(browser)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--chrome", required=True, type=Path)
    cases = parser.add_mutually_exclusive_group()
    cases.add_argument("--new-tab", action="store_true",
                        help="Exercise the first new tab instead of the page present at connect")
    cases.add_argument("--observed-tab", action="store_true", help="Connect to a previously observed unowned tab")
    cases.add_argument("--foreign-tab", action="store_true", help="Verify an existing owner keeps its tab")
    cases.add_argument("--switch-endpoint", action="store_true", help="Switch to a second browser in the same session")
    args = parser.parse_args()
    run(str(args.cli.resolve(strict=True)), str(args.chrome.resolve(strict=True)), args.new_tab, args.foreign_tab, args.observed_tab, args.switch_endpoint)
