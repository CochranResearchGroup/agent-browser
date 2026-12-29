"""Exercise ordinary CLI and MCP entry points from a private enrolled seat."""

import base64
from io import BytesIO
import json
import os
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory
import unittest


def client_environment(root):
    return {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "XDG_RUNTIME_DIR": str(root),
        "TMPDIR": str(root),
    }


class InstalledLifecycleTest(unittest.TestCase):
    def test_enrolled_seat_never_falls_back_if_lifecycle_socket_is_unavailable(self):
        from test_clients import ClientParity, start_process

        with TemporaryDirectory(prefix="t") as directory:
            root = Path(directory)
            route = root / "ab-san"
            route.mkdir(mode=0o700)
            with socket.socket(socket.AF_UNIX) as stopped:
                stopped.bind(str(route / "task.sock"))
                (route / "task.sock").chmod(0o600)
            for args, text in ((["mcp", "--help"], "continue TASK_ID"), (["--version"], "agent-browser")):
                info = subprocess.run([os.environ["P319_CLI"], *args], env=client_environment(root),
                                      capture_output=True, timeout=10, text=True)
                self.assertEqual(info.returncode, 0, info.stderr)
                self.assertIn(text, info.stdout)
            run = subprocess.run(
                [os.environ["P319_CLI"], "--json", "open", "http://127.0.0.1:1/private-lifecycle-marker"],
                env=client_environment(root), capture_output=True, timeout=40, text=True,
            )
            self.assertNotEqual(run.returncode, 0)
            reply = json.loads(run.stdout)
            self.assertEqual(reply["failure"]["code"], "sanitizer_withheld")
            self.assertNotIn("private-lifecycle-marker", run.stdout + run.stderr)
            with start_process(client_environment(root), os.environ["P319_CLI"], "mcp", "serve") as mcp:
                args = {
                    "taskId": "closed-fixture",
                    "action": "evaluate",
                    "params": {"script": "private-lifecycle-marker"},
                }
                reply = ClientParity().rpc(mcp, "tools/call", {
                    "name": "browser_command", "arguments": args,
                })
                self.assertEqual(reply["structuredContent"]["code"], "sanitizer_withheld")
                self.assertTrue(reply["isError"])
                self.assertNotIn("private-lifecycle-marker", json.dumps(reply))
            self.assertFalse((root / "agent-browser").exists())

    def exercise_disposable(self, *, mcp, enabled):
        from concurrent.futures import ThreadPoolExecutor
        from contextlib import ExitStack, nullcontext
        from dataclasses import replace
        from select import select
        from threading import Event
        from uuid import uuid4

        from playwright.sync_api import sync_playwright
        from sanitizer.delivery import Broker, Identity
        from sanitizer.transport import serve as redeem
        from gateway import Runtime, Session
        from lifecycle import Admission, BrowserTask, Lifecycle, TaskIdentity, serve
        from protected import BrowserHost
        from retained import RetainedObservation, RetainedSource
        from settings import SettingsChange, SettingsStore
        from test_clients import start_process

        url = "https://example.invalid/demo/MarkerABC"
        profile = "disposable:p319-fixture"
        expression = (
            "window.evaluations = (window.evaluations || 0) + 1; "
            "document.querySelector('p').textContent"
        )
        retained_id = "7" * 32
        admission = Admission(
            "task-fixture", "local-fixture", "test-agent", "Disposable workflow", url, profile,
        )
        with TemporaryDirectory(prefix="t") as directory, ExitStack() as cleanup:
            root = Path(directory)
            env = client_environment(root)
            self.assertFalse(any(key.startswith("AGENT_BROWSER_") for key in env))
            settings = SettingsStore(root / "settings.db", "demo")
            if enabled:
                settings.change(SettingsChange("profile", "enabled", profile), source="cli")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            driver = cleanup.enter_context(sync_playwright())
            endpoint = str(root / "redeem")
            broker = None
            if enabled:
                broker = Broker(root / "broker", lambda: (10, 11))
                cleanup.callback(broker.db.close)
                broker.activate("demo", [{
                    "name": "Disposable profile only", "app": "agent-browser",
                    "profile_ids": [profile], "context": "browser",
                    "rules": [
                        {"search": "MarkerABC", "replace": "Customer"},
                        {"region": [200, 160, 280, 200], "action": "mask"},
                    ],
                }])
                cleanup.enter_context(redeem(broker, endpoint))
            opened = []
            effects = []
            wrong_target = Event()

            def launch(admitted):
                self.assertEqual(admitted, admission)
                browser = driver.chromium.launch(executable_path="/opt/google/chrome/chrome")
                cleanup.callback(browser.close)
                context = browser.new_context()
                page = context.new_page()
                def fixture_route(route):
                    if route.request.url == url:
                        route.fulfill(
                            content_type="text/html", body="""<title>Demo MarkerABC</title>
                            <section aria-label="Safe DOM"><p>MarkerABC</p></section>
                            <button onclick="window.calls=(window.calls||0)+1">Public control</button>
                            <div style="position:absolute;left:200px;top:160px;width:80px;
                                height:40px;background:red"></div>""",
                        )
                    else:
                        route.abort()

                context.route("**/*", fixture_route)
                page.goto(url)
                process = browser.new_browser_cdp_session()
                document = context.new_cdp_session(page)

                def identity():
                    pid = next(x["id"] for x in process.send("SystemInfo.getProcessInfo")["processInfo"]
                               if x["type"] == "browser")
                    target = document.send("Target.getTargetInfo")["targetInfo"]["targetId"]
                    return TaskIdentity(task_id, profile, browser_id, "tab-" + target, target, pid)

                task_id, browser_id = uuid4().hex, uuid4().hex
                binding = identity()
                opened.append(binding)

                def ordinary(argv):
                    if argv == ["get", "url"]:
                        return page.url
                    if argv == ["get", "title"]:
                        return page.title()
                    if argv == ["get", "page"]:
                        return {"url": page.url, "title": page.title()}
                    if argv == ["snapshot"]:
                        return {"snapshot": page.locator("body").aria_snapshot(), "refs": {
                            "e1": {"role": "button", "name": "Public control"},
                            "e2": {"role": "region", "name": "Safe DOM"},
                        }}
                    if argv == ["get", "html", "@e2"]:
                        return page.get_by_role("region", name="Safe DOM").inner_html()
                    if argv == ["screenshot"]:
                        return {"jpeg": base64.b64encode(page.screenshot(type="jpeg")).decode(),
                                "metadata": {"url": page.url, "title": page.title()}}
                    if argv == ["click", "@e1"]:
                        page.get_by_role("button", name="Public control").click()
                        return {"clicked": True}
                    if argv == ["eval", expression]:
                        return page.evaluate(argv[1])
                    raise ValueError("unsupported browser command")

                host = BrowserHost(
                    broker, Identity("host", "demo", "agent-browser", task_id), page, endpoint,
                    lambda candidate, title: candidate == url and title == "Demo MarkerABC",
                ) if broker else None
                retained_text = page.locator("p").inner_text()
                retained = RetainedObservation(
                    retained_id, "history", "text/plain", "demo", profile, page.url, page.title(),
                    lambda: retained_text, lambda: not wrong_target.is_set())
                source = RetainedSource("demo", lambda record: nullcontext(
                    retained if record == retained_id else None))
                session = Session(profile, ordinary, runtime=runtime, host=host, retained=source)

                def close():
                    effects.append(page.evaluate("() => [window.calls, window.evaluations]"))
                    browser.close()
                    return not browser.is_connected()

                def verify():
                    current = identity()
                    return replace(current, target_id="different-target") if wrong_target.is_set() else current

                return BrowserTask(binding, session, verify=verify, close=close)

            lifecycle = Lifecycle(admission, launch=launch, isolated=lambda: True)
            stop, ready = Event(), Event()

            def cli(*argv, ok=True, code="sanitizer_withheld"):
                reply = subprocess.run([os.environ["P319_CLI"], "--json", *argv], env=env,
                                       capture_output=True, text=True, timeout=40)
                parsed = json.loads(reply.stdout)
                self.assertEqual(reply.returncode, 0 if ok else 1, parsed)
                self.assertEqual(parsed["success"], ok)
                if not ok:
                    self.assertEqual(parsed["failure"]["code"], code)
                    self.assertNotIn("MarkerABC", reply.stdout + reply.stderr)
                    return
                return parsed["data"]

            def check():
                try:
                    self.assertTrue(ready.wait(5))
                    if mcp:
                        with start_process(env, os.environ["P319_CLI"], "mcp", "serve") as process:
                            count = 0

                            def rpc(method, params):
                                nonlocal count
                                count += 1
                                process.stdin.write(json.dumps({
                                    "jsonrpc": "2.0", "id": count, "method": method, "params": params,
                                }) + "\n")
                                process.stdin.flush()
                                self.assertTrue(select([process.stdout], [], [], 40)[0], "MCP reply timed out")
                                return json.loads(process.stdout.readline())["result"]

                            def call(name, args, *, ok=True, code="sanitizer_withheld"):
                                response = rpc("tools/call", {"name": name, "arguments": args})
                                self.assertEqual(response["isError"], not ok, response)
                                reply = json.loads(response["content"][0]["text"])
                                self.assertEqual(reply["success"], ok)
                                self.assertEqual(reply["tool"], name)
                                if not ok:
                                    self.assertEqual(reply["failure"]["code"], code)
                                    self.assertNotIn("MarkerABC", json.dumps(response))
                                    return
                                return reply["data"]

                            rpc("initialize", {"protocolVersion": "2025-06-18"})
                            names = {tool["name"] for tool in rpc("tools/list", {})["tools"]}
                            self.assertTrue({"browser_open", "browser_continue", "browser_close"} <= names)
                            payload = {
                                "taskKey": admission.task_key, "profileMode": "disposable", "url": url,
                                "requestId": admission.task_key, "serviceName": admission.service,
                                "agentName": admission.agent, "taskName": admission.name,
                            }
                            call("browser_open", {**payload, "profile": "other"}, ok=False)
                            first = call("browser_open", payload)
                            arguments = {"taskId": first["taskId"]}
                            evaluate = {**arguments, "action": "evaluate", "params": {
                                "script": expression,
                            }}
                            if enabled:
                                call("browser_command", evaluate, ok=False)
                            else:
                                self.assertIn("browser_command", names)
                                self.assertEqual(call("browser_command", evaluate), {"result": "MarkerABC"})
                            self.check_page(
                                call("browser_get_url", arguments)["url"],
                                call("browser_get_title", arguments)["title"],
                                call("browser_screenshot", arguments), url, enabled,
                            )
                            rows = call("browser_snapshot", arguments)["refs"]
                            ref = next(key for key, value in rows.items() if value["name"] == "Safe DOM")
                            self.assertEqual(call("browser_get_html", {
                                **arguments, "selector": "@" + ref,
                            })["html"], "<p>Customer</p>" if enabled else "<p>MarkerABC</p>")
                            for tool in ("browser_console", "browser_errors", "browser_network",
                                         "browser_download", "browser_artifact", "browser_history"):
                                call(tool, arguments, ok=False)
                            call("browser_screenshot", {**arguments, "path": "raw.jpg"}, ok=False)
                            call("browser_command", {**evaluate, "taskId": "other"}, ok=False)
                            call("browser_command", {**evaluate, "action": "diagnostics"}, ok=False)
                            call("browser_command", {
                                **evaluate, "params": {**evaluate["params"], "profileId": "other"},
                            }, ok=False)
                            retained_args = {**arguments, "recordId": retained_id}
                            retained = call("browser_read_retained", retained_args)
                            self.assertEqual(retained["observation"], "Customer" if enabled else "MarkerABC")
                            call("browser_read_retained", {**retained_args, "taskId": "other"},
                                 ok=False, code="retained_observation_withheld")
                            resume = lambda **a: call("browser_continue", arguments | a)
                            observe = lambda: call("browser_snapshot", arguments)
                            activate = lambda ref: call("browser_click", arguments | {"selector": ref})
                            status = lambda: call("sanitizer_status", arguments)
                            close = lambda: call("browser_close", arguments)
                            def mismatch():
                                call("browser_continue", {"taskId": "other"}, ok=False)
                                call("browser_continue", arguments | {"profileId": "other"}, ok=False)
                                call("browser_close", {"taskId": "other"}, ok=False)
                                wrong_target.set()
                                try:
                                    call("browser_continue", arguments, ok=False)
                                finally:
                                    wrong_target.clear()

                            reopen = lambda: call("browser_open", payload)
                            self.check_task(first, resume, observe, activate, status, close,
                                            mismatch, reopen, enabled)
                            call("browser_continue", arguments, ok=False)
                    else:
                        cli("open", url + "/other", ok=False)
                        first = cli("open", url)
                        if enabled:
                            cli("eval", expression, ok=False)
                        else:
                            self.assertEqual(cli("eval", expression), {"result": "MarkerABC"})
                        self.check_page(cli("get", "url")["url"], cli("get", "title")["title"],
                                        cli("screenshot"), url, enabled)
                        rows = cli("snapshot")["refs"]
                        ref = next(key for key, value in rows.items() if value["name"] == "Safe DOM")
                        self.assertEqual(cli("get", "html", "@" + ref)["html"],
                                         "<p>Customer</p>" if enabled else "<p>MarkerABC</p>")
                        for args in (["console"], ["errors"], ["network", "requests"],
                                     ["download", "@e1"], ["artifact", "read", "previous"], ["history"],
                                     ["screenshot", "raw.jpg"]):
                            cli(*args, ok=False)
                        retained = cli("retained", "read", retained_id)
                        self.assertEqual(retained["observation"], "Customer" if enabled else "MarkerABC")
                        cli("retained", "read", "8" * 32, ok=False, code="retained_observation_withheld")
                        resume = lambda **_: cli("continue", first["taskId"])
                        observe = lambda: cli("snapshot")
                        activate = lambda ref: cli("click", ref)
                        status = lambda: cli("sanitizer", "status")
                        close = lambda: cli("close")
                        def mismatch():
                            cli("continue", "other", ok=False)
                            cli("close", "other", ok=False)
                            wrong_target.set()
                            try:
                                cli("continue", first["taskId"], ok=False)
                            finally:
                                wrong_target.clear()

                        reopen = lambda: cli("open", url)
                        self.check_task(first, resume, observe, activate, status, close,
                                        mismatch, reopen, enabled)
                        cli("continue", first["taskId"], ok=False)
                finally:
                    stop.set()

            with ThreadPoolExecutor(1) as worker:
                checked = worker.submit(check)
                serve(root, lifecycle, stop, ready=ready)
                checked.result()
            self.assertEqual(len(opened), 1, "Open replay and mismatches cannot start another browser")
            self.assertEqual(effects, [[1, None if enabled else 1]],
                             "Only the admitted click and any permitted evaluation can execute")
            self.assertFalse((root / "agent-browser").exists(), "Managed clients never enter native fallback")

    def check_page(self, actual_url, title, screenshot, original_url, enabled):
        from PIL import Image

        marker = "Customer" if enabled else "MarkerABC"
        self.assertEqual(actual_url, original_url.replace("MarkerABC", marker))
        self.assertEqual(title, f"Demo {marker}")
        self.assertEqual(screenshot["metadata"], {"url": actual_url, "title": title})
        with Image.open(BytesIO(base64.b64decode(screenshot["jpeg"], validate=True))) as image:
            self.assertEqual(image.format, "JPEG")
            red, green, blue = image.getpixel((240, 180))
            if enabled:
                self.assertLess(red + green + blue, 40)
            else:
                self.assertGreater(red, 230)
                self.assertLess(green + blue, 25)

    def check_task(self, first, resume, observe, activate, status, close, mismatch, reopen, enabled):
        fields = ("taskId", "profileId", "browserId", "tabId", "targetId")
        identity = {field: first[field] for field in fields}
        self.assertTrue(all(identity.values()))
        self.assertEqual(identity["profileId"], "disposable:p319-fixture")
        self.assertEqual(first["title"], "Demo Customer" if enabled else "Demo MarkerABC")
        self.assertEqual(status()["enabled"], enabled)
        if enabled:
            self.assertFalse(status()["inherited"])
            self.assertTrue(status()["connected"])
        else:
            self.assertFalse(status()["connected"])
        snapshot = observe()
        self.assertIn("Public control", snapshot["snapshot"])
        self.assertIn("Customer" if enabled else "MarkerABC", snapshot["snapshot"])
        if enabled:
            self.assertNotIn("MarkerABC", json.dumps(snapshot))
        public = next(key for key, ref in snapshot["refs"].items()
                      if ref["role"] == "button" and ref["name"] == "Public control")
        self.assertEqual(activate("@" + public)["clicked"], "@" + public)
        mismatch()
        continued = resume()
        self.assertEqual({field: continued[field] for field in fields}, identity)
        self.assertEqual(continued["status"], "observed")
        self.assertTrue(continued["urlObserved"])
        self.assertGreater(continued["briefing"]["processPid"], 0)
        self.assertEqual(reopen()["taskId"], first["taskId"])
        self.assertEqual(close()["disposition"], "browser_closed")
        self.assertTrue(close()["closed"], "Exact Close replay reads the completed close")

    def test_ordinary_installed_cli_lifecycle(self):
        for enabled in (True, False):
            with self.subTest(enabled=enabled):
                self.exercise_disposable(mcp=False, enabled=enabled)

    def test_ordinary_installed_mcp_lifecycle(self):
        for enabled in (True, False):
            with self.subTest(enabled=enabled):
                self.exercise_disposable(mcp=True, enabled=enabled)
