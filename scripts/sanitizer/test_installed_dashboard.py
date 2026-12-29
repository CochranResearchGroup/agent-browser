"""Exercise the installed dashboard shield with a synthetic authenticated owner."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, ExitStack
from dataclasses import replace
from http.cookies import SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import urlencode, urlsplit
from threading import Event, Thread
import time
import unittest

from fastapi import FastAPI
from fastapi.testclient import TestClient
from playwright.sync_api import expect, sync_playwright
from sanitizer.delivery import Broker, Identity
from sanitizer.management import Management, serve_management
from sanitizer.transport import serve as serve_redemption
from sanitizer_editor import Client

from codex_host import OperatorPeer
from dashboard_operator import DashboardOperator, DashboardTarget
from delegation import DelegationStore
from gateway import serve
from host_setup import host_setup_diagnostics
from lifecycle import Admission, TaskIdentity
from operator_status import OperatorSettings, OperatorSetup
from overrides import stable_time_bounds
from settings import SettingsChange, SettingsStore
from supervisor import BrowserLease, Supervisor
from test_dashboard_editor import OWNER as FIXTURE_HUMAN, operator_ingress, principal
import test_installed_workflow as installed_workflow
from test_installed_workflow import (
    FIRST_REGION, HTML, MARKER, PROFILE, SECOND_REGION, TITLE, URL,
    process_generation, rule_list,
)


OWNER = FIXTURE_HUMAN.user
STATUS = "/api/operator/sanitizer/status"
SETTINGS = "/api/operator/sanitizer/settings"


class ProductionEditorClient(Client):
    environment = "production"


@contextmanager
def dashboard_ingress(binary, root, operator_socket):
    """Use the installed HTTP listener and have it verify the fixture's session."""

    operator_ticket, peer_ticket = secrets.token_hex(16), secrets.token_hex(16)

    class Verify(BaseHTTPRequestHandler):
        def do_GET(self):
            ticket = SimpleCookie(self.headers.get("Cookie", "")).get("fixture_dashboard")
            owner = {operator_ticket: OWNER, peer_ticket: "peer"}.get(
                ticket.value if ticket is not None else None)
            self.send_response(200 if owner else 401)
            if owner:
                self.send_header("Remote-User", owner)
            self.end_headers()

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Verify) as server, socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
        reserve.close()
        root.mkdir(mode=0o700)
        environment = {
            "HOME": str(root), "XDG_RUNTIME_DIR": str(root), "PATH": os.environ["PATH"],
            "AGENT_BROWSER_DASHBOARD": "1", "AGENT_BROWSER_DASHBOARD_BACKEND_ONLY": "1",
            "AGENT_BROWSER_DASHBOARD_PORT": str(port), "AGENT_BROWSER_DASHBOARD_AUTH_DIR": str(root / "auth"),
            "AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL":
                f"http://127.0.0.1:{server.server_port}/api/authz/forward-auth",
            "AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL": "https://fixture.invalid/",
            "AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET": str(operator_socket),
        }
        listener = Thread(target=server.serve_forever)
        listener.start()
        try:
            with subprocess.Popen([binary], env=environment, stdout=subprocess.DEVNULL,
                                  stderr=subprocess.DEVNULL) as backend:
                try:
                    deadline = time.monotonic() + 90
                    while time.monotonic() < deadline:
                        if backend.poll() is not None:
                            raise AssertionError("Installed dashboard exited before listening")
                        with socket.socket() as probe:
                            if not probe.connect_ex(("127.0.0.1", port)):
                                break
                        time.sleep(0.05)
                    else:
                        raise AssertionError("Installed dashboard listener unavailable")
                    yield f"http://127.0.0.1:{port}", operator_ticket, peer_ticket
                finally:
                    backend.terminate()
        finally:
            server.shutdown()
            listener.join()


class InstalledDashboard(unittest.TestCase):
    def test_shield_tracks_the_admitted_tab_through_editor_changes_and_outage(self):
        package = os.environ.get("P319_INSTALLED_PACKAGE")
        if package is None:
            self.skipTest("P319_INSTALLED_PACKAGE must point to a private pnpm installation")
        package = Path(package).resolve(strict=True)
        cli = package / "node_modules/.bin/agent-browser"
        binary = package / "node_modules/agent-browser/bin/agent-browser-linux-x64"
        self.assertTrue(cli.is_file() and binary.is_file())
        root_parent = Path(os.environ["P319_WORKFLOW_ROOT"]).resolve(strict=True)
        chrome = os.environ.get("P319_CHROME", "/opt/google/chrome/chrome")
        with TemporaryDirectory(dir=root_parent, prefix="dash-") as temporary, ExitStack() as lifetime:
            root = Path(temporary)
            seat = root / "seat"
            seat.mkdir(mode=0o700)
            owner_browser = lifetime.enter_context(sync_playwright())
            active = Broker(root / "active", stable_time_bounds)
            draft = Broker(root / "draft", stable_time_bounds)
            lifetime.callback(active.db.close)
            lifetime.callback(draft.db.close)
            manager = Management(draft, active, secrets.token_bytes(32))
            human = Identity("human", OWNER, "editor", secrets.token_hex(16))
            management_path, redemption_path = str(root / "manage"), str(root / "redeem")
            lifetime.enter_context(serve_management(manager, management_path,
                lambda pid, uid, _gid: human if (pid, uid) == (os.getpid(), os.geteuid()) else None))
            redemption = lifetime.enter_context(ExitStack())
            redemption.enter_context(serve_redemption(active, redemption_path))
            client = ProductionEditorClient(management_path, os.geteuid(), OWNER)
            baseline = client("save", revision=client("read")["revision"], lists=rule_list("CobaltA", [FIRST_REGION]))
            client("activate", environment="production", revision=baseline["revision"])

            inventory = root / "inventory"
            inventory.touch(mode=0o600)
            inventory.write_text(json.dumps({
                "schema": "agent-browser.sanitizer-inventory.v1", "owner": OWNER, "generation": 1,
                "asbaApplication": "scrapaper", "previous": None,
                "consumers": [{"name": app, "protocols": [1]} for app in ("agent-browser", "scrapaper")],
                "active": {"revision": "a" * 40, "protocol": 1, "editorSocket": management_path,
                           "serviceUid": os.geteuid()},
            }))
            settings = OperatorSettings(SettingsStore(root / "settings", OWNER), profiles=[PROFILE])
            initial_settings = settings.apply(SettingsChange("profile", "enabled", PROFILE),
                                               source="dashboard")["result"]
            setup = OperatorSetup(OWNER, host_setup_diagnostics(OWNER, inventory_path=inventory),
                                  integration_enabled=lambda: settings.read()["result"]["masterEnabled"])
            admission = Admission("dashboard-fixture", "synthetic-service", "synthetic-agent",
                                  "Dashboard synthetic task", URL, PROFILE)
            operator = lifetime.enter_context(OperatorPeer(OWNER, pid=os.getpid(), uid=os.geteuid()))
            scope = {}
            launches = []

            def launch(request):
                self.assertEqual(request, admission)
                browser = owner_browser.chromium.launch(executable_path=chrome)
                lifetime.callback(browser.close)
                context = browser.new_context(viewport={"width": 800, "height": 480})
                context.route("**/*", lambda route: route.fulfill(content_type="text/html", body=HTML)
                              if route.request.url == URL else route.abort())
                page = context.new_page()
                page.goto(URL)
                cdp = context.new_cdp_session(page)
                process = browser.new_browser_cdp_session()
                task, browser_id = secrets.token_hex(16), secrets.token_hex(16)

                def identity():
                    target = cdp.send("Target.getTargetInfo")["targetInfo"]["targetId"]
                    pid = next(row["id"] for row in process.send("SystemInfo.getProcessInfo")["processInfo"]
                               if row["type"] == "browser")
                    return TaskIdentity(task, PROFILE, browser_id, "tab-" + target, target, pid)

                binding = identity()
                generation = process_generation(binding.process_pid)
                self.assertIsNotNone(generation)
                launches.append((binding, generation))
                scope.update(page=page, selected=DashboardTarget(
                    browser_id, binding.tab_id, task, binding.target_id, PROFILE, "initial"))

                def verify():
                    if process_generation(binding.process_pid) == generation:
                        return identity()
                    return None

                def ordinary(argv):
                    if argv == ["get", "page"]:
                        return {"url": page.url, "title": page.title()}
                    if argv == ["get", "url"]:
                        return page.url
                    if argv == ["eval", "document.querySelector('p').textContent"]:
                        return page.locator("p").inner_text()
                    raise ValueError("unsupported fixture operation")

                def close():
                    scope.clear()
                    browser.close()
                    return not browser.is_connected() and process_generation(binding.process_pid) != generation

                return BrowserLease(binding, page, ordinary, lambda url, title: (url, title) == (URL, TITLE),
                                    verify, close)

            sandbox = [
                "bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
                "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin",
                "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64",
                "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
                "--ro-bind", str(seat), "/run/ab-seat",
                "--ro-bind", str(package), str(package), "--chdir", "/tmp",
                "--setenv", "HOME", "/tmp", "--setenv", "XDG_RUNTIME_DIR", "/run/ab-seat",
                "--setenv", "PATH", "/usr/bin:/bin",
            ]
            sandbox_ready = Event()
            host = Supervisor(
                admission, operator=operator, inventory=inventory, generation=1, broker=active,
                endpoint=redemption_path, settings=settings, journal=DelegationStore(root / "journal"),
                binary=cli, deadline=stable_time_bounds()[1] + 180,
                codex=os.environ["P319_WORKFLOW_CODEX"], cwd=root, env={"PATH": os.environ["PATH"]},
                launch_isolated=lambda *args, **kw: self.fail("Unexpected model launch"),
                launch_browser=launch, isolated=sandbox_ready.is_set,
                spawn_agent=lambda args, **kw: subprocess.Popen([*sandbox, *args], **kw),
            )

            def run_cli(*args, denied=False):
                result = installed_workflow.InstalledWorkflow.execute([*sandbox, str(cli), "--json", *args])
                response = json.loads(result.stdout)
                self.assertEqual(result.returncode, int(denied), response)
                self.assertEqual(response["success"], not denied)
                if denied:
                    self.assertEqual(response["failure"]["code"], "sanitizer_withheld")
                    self.assertNotIn(MARKER, result.stdout + result.stderr)
                return response["data"]

            app = FastAPI()
            http = lifetime.enter_context(TestClient(app, base_url="https://editor.test"))
            editor_ticket = secrets.token_hex(16)
            editor_origin = lifetime.enter_context(operator_ingress(http, {}, root,
                                                                    operator_cookie=editor_ticket))
            dashboard = DashboardOperator(OWNER, host.dispatch, lambda: scope.get("selected"),
                                          editor_origin=editor_origin, settings=settings, setup=setup)
            dashboard.mount(app, client, principal)
            operator_stop, operator_ready = Event(), Event()
            operator_socket = root / "operator"
            listener = Thread(target=serve, args=(operator_socket, dashboard, operator_stop),
                              kwargs={"ready": operator_ready})
            listener.start()

            def shutdown_operator():
                operator_stop.set()
                listener.join()

            lifetime.callback(shutdown_operator)
            self.assertTrue(operator_ready.wait(5))
            origin, dashboard_ticket, peer_ticket = lifetime.enter_context(
                dashboard_ingress(binary, root / "web", operator_socket))
            probe = installed_workflow.InstalledWorkflow.execute([
                *sandbox, "/bin/sh", "-c",
                'test ! -e "$1" && test -d /run/ab-seat && test "$HOME" = /tmp',
                "isolation", str(operator_socket),
            ])
            self.assertEqual(probe.returncode, 0, "The agent seat must be isolated from operator access")
            sandbox_ready.set()
            stop, ready = Event(), Event()

            def workflow():
                try:
                    self.assertTrue(ready.wait(5))
                    probe = installed_workflow.InstalledWorkflow.execute([
                        *sandbox, "/usr/bin/test", "-S", "/run/ab-seat/ab-san/task.sock",
                    ])
                    self.assertEqual(probe.returncode, 0, "The isolated agent requires its task socket")
                    first = run_cli("open", URL)
                    self.exercise_shield(chrome, origin, editor_origin, first, host, scope, run_cli,
                                         redemption, active, redemption_path,
                                         dashboard_ticket, peer_ticket, editor_ticket)
                    self.assertTrue(run_cli("close", first["taskId"])["closed"])
                finally:
                    sandbox_ready.clear()
                    stop.set()

            with ThreadPoolExecutor(1) as worker:
                result = worker.submit(workflow)
                host.serve(seat, stop, ready=ready)
                result.result()
            self.assertEqual(len(launches), 1, "All observations used one supervised browser")
            binding, generation = launches[0]
            self.assertNotEqual(process_generation(binding.process_pid), generation)
            self.assertFalse((seat / "ab-san/task.sock").exists())
            self.assertFalse(active.pending)
            final_settings = settings.read()["result"]
            for key in ("masterEnabled", "globalEnabled", "profiles"):
                self.assertEqual(final_settings[key], initial_settings[key])
        self.assertFalse(root.exists(), "The disposable task directory must be removed")

    def exercise_shield(self, chrome, origin, editor_origin, first, host, scope, run_cli,
                        redemption, active, redemption_path, dashboard_ticket, peer_ticket,
                        editor_ticket):
        csrf = secrets.token_hex(16)
        browser_id, tab_id, task_id, target_id = (first[key] for key in
            ("browserId", "tabId", "taskId", "targetId"))
        status = origin + STATUS + "?" + urlencode({"browserId": browser_id, "tabId": tab_id})
        dashboard_url = origin + "/?" + urlencode({
            "browser": browser_id, "tab": tab_id, "session": task_id,
        })

        def observations(text, mask):
            current = run_cli("continue", task_id)
            for key in ("taskId", "profileId", "browserId", "tabId", "targetId", "briefing"):
                self.assertEqual(current[key], first[key], key)
            result = run_cli("snapshot")
            ref = "@" + next(key for key, node in result["refs"].items()
                             if node["role"] == "region" and node["name"] == "Observed DOM")
            self.assertEqual(run_cli("get", "html", ref)["html"], f"<p>{text}</p>")
            installed_workflow.InstalledWorkflow.assert_pixels(self, run_cli("screenshot"), mask)

        observations("CobaltA", (True, False))
        live = {"state": "live"}

        def workspace():
            return {"success": True, "data": {"browserRuntime": {"workspace": {
                "schemaVersion": "agent-browser.managed-workspace.v1", "source": "managed-owner",
                "observedAtMs": int(time.time() * 1000),
                "profiles": {PROFILE: {"id": PROFILE, "name": "Synthetic profile", "kind": "disposable"}},
                "browsers": {browser_id: {"id": browser_id, "pid": first["briefing"]["processPid"],
                    "profileId": PROFILE, "state": "running", "presence": live,
                    "activeSessionIds": [task_id]}},
                "sessions": {task_id: {"id": task_id, "browserId": browser_id,
                    "profileId": PROFILE, "name": "Dashboard synthetic task"}},
                "tabs": {tab_id: {"id": tab_id, "targetId": target_id, "browserId": browser_id,
                    "sessionId": task_id, "url": URL, "title": TITLE, "presence": live}},
            }}}}

        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(executable_path=chrome)
            try:
                context = browser.new_context(ignore_https_errors=True)
                context.set_default_timeout(10000)
                context.set_default_navigation_timeout(30000)

                def fixture_network(route):
                    parts = urlsplit(route.request.url)
                    source = f"{parts.scheme}://{parts.netloc}"
                    if source == origin and parts.path == "/api/service/status":
                        # Supply the real retained Chromium task's owner projection.
                        # The installed UI and sanitizer HTTP routes run unchanged.
                        return route.fulfill(json=workspace())
                    if source in {origin, editor_origin}:
                        return route.continue_()
                    return route.abort()

                context.route("**/*", fixture_network)
                self.assertEqual(context.request.get(status, headers={"Remote-User": OWNER}).status, 401)
                context.add_cookies([{"name": "fixture_dashboard", "value": peer_ticket,
                                      "url": origin}])
                self.assertEqual(context.request.get(status).status, 404)
                context.add_cookies([{"name": "fixture_dashboard", "value": dashboard_ticket,
                                      "url": origin}])
                reply = context.request.get(status)
                self.assertEqual(reply.status, 200)
                self.assertEqual(reply.headers["cache-control"], "no-store")
                protected = reply.json()
                self.assertEqual(protected["selection"], {
                    "browserId": browser_id, "tabId": tab_id, "sessionId": task_id,
                    "targetId": target_id, "profileId": PROFILE,
                })
                self.assertEqual(protected["protection"], "On")
                self.assertIsInstance(protected["lastDelivery"], (float, int))
                self.assertEqual(context.request.get(status.replace(tab_id, "wrong")).status, 404)
                self.assertEqual(context.request.get(protected["previewUrl"],
                    headers={"x-fixture-agent": OWNER}).status, 403)

                context.add_cookies([
                    {"name": "fixture_operator", "value": editor_ticket, "url": editor_origin},
                    {"name": "sanitizer_csrf", "value": csrf, "url": editor_origin},
                ])
                page = context.new_page()
                page.goto(dashboard_url)
                page.get_by_role("button", name="Sanitizer: Protected").click()
                expect(page.get_by_text(PROFILE, exact=True)).to_be_visible()
                expect(page.get_by_text("Last protected delivery", exact=True)).to_be_visible()
                page.get_by_role("tab", name="Diagnostics and previews").click()
                expect(page.get_by_text("Service connectivity", exact=True)).to_be_visible()
                expect(page.get_by_text("Compatible", exact=True)).to_be_visible()
                with page.expect_popup() as diagnostics:
                    page.get_by_role("link", name="Open private previews").click()
                preview = diagnostics.value
                expect(preview).to_have_url(protected["previewUrl"])
                preview.get_by_role("link", name="Compare selected tab").click()
                expect(preview.get_by_role("heading", name="Compare protections", exact=True)).to_be_visible()
                preview.close()

                page.get_by_role("tab", name="Rules and lists").click()
                tabs = page.get_by_role("tablist", name="Sanitizer sections")
                for width in (390, 768, 1280):
                    page.set_viewport_size({"width": width, "height": 720})
                    bottom = tabs.bounding_box()
                    for tab in tabs.get_by_role("tab").all():
                        box = tab.bounding_box()
                        self.assertLessEqual(box["y"] + box["height"], bottom["y"] + bottom["height"] + 1,
                                             f"Tab overlaps the panel at width {width}")
                editor_link = page.get_by_role("link", name="Open Sanitizer editor")
                expect(editor_link).to_have_attribute("href", protected["editorUrl"])
                with page.expect_popup() as opened:
                    editor_link.click()
                editor = opened.value
                expect(editor).to_have_url(protected["editorUrl"])
                expect(editor.locator("[data-panel-context]")).to_have_text(f"{TITLE} · {URL}")
                progress = editor.locator("[data-save-status]")
                expect(progress).to_have_text("Applied")

                def edit(action, data):
                    response = editor.request.post(editor.url + "/" + action, data=data, headers={
                        "Origin": editor_origin, "X-Sanitizer-CSRF": csrf,
                    })
                    self.assertEqual(response.status, 200)
                    return response.json()

                edit("save", {"revision": edit("read", {})["revision"],
                              "lists": rule_list("CobaltB", [SECOND_REGION])})
                editor.reload()
                expect(progress).to_contain_text("Draft saved")
                with editor.expect_response("**/editor/activate") as activation:
                    editor.get_by_role("button", name="Apply changes", exact=True).click()
                self.assertEqual(activation.value.status, 200)
                expect(progress).to_have_text("Applied")
                observations("CobaltB", (False, True))

                with editor.expect_response("**/editor/rollback") as rollback:
                    editor.get_by_role("button", name="Rollback", exact=True).click()
                self.assertEqual(rollback.value.status, 200)
                observations("CobaltA", (True, False))
                old_editor = editor.url

                host.dispatch(lambda _owner: scope["page"].reload())
                self.assertEqual(context.request.get(old_editor).status, 403)
                self.assertEqual(context.request.get(protected["previewUrl"]).status, 403)
                refreshed = context.request.get(status).json()["editorUrl"]
                self.assertNotEqual(refreshed, old_editor)
                page.evaluate("window.dispatchEvent(new Event('focus'))")
                expect(editor_link).to_have_attribute("href", refreshed)

                def reconnect(_owner):
                    scope["selected"] = replace(scope["selected"], epoch="reconnected")

                host.dispatch(reconnect)
                self.assertEqual(context.request.get(refreshed).status, 403)
                fresh = context.request.get(status).json()["editorUrl"]
                self.assertNotEqual(fresh, refreshed)
                self.assertEqual(context.request.get(fresh).status, 200)
                stale_write = editor.request.post(refreshed + "/rollback", data={}, headers={
                    "Origin": editor_origin, "X-Sanitizer-CSRF": csrf,
                })
                self.assertEqual(stale_write.status, 403)
                page.reload()
                page.get_by_role("button", name="Sanitizer: Protected").click()
                page.get_by_role("tab", name="Rules and lists").click()
                expect(editor_link).to_have_attribute("href", fresh)
                observations("CobaltA", (True, False))

                redemption.close()
                run_cli("snapshot", denied=True)
                shield = page.locator(".sanitizer-shield")
                page.evaluate("window.dispatchEvent(new Event('focus'))")
                expect(shield).to_have_attribute("aria-label", "Sanitizer: Outage blocked")
                page.get_by_role("tab", name="Protection settings").click()
                with page.expect_response(lambda response: response.url.endswith(SETTINGS)
                                          and response.request.method == "POST") as disabled:
                    page.get_by_role("button", name="Turn master switch off").click()
                self.assertEqual(disabled.value.status, 200)
                expect(shield).to_have_attribute("aria-label", "Sanitizer: Integration disabled")
                self.assertEqual(run_cli("eval", "document.querySelector('p').textContent"), {"result": MARKER})

                with page.expect_response(lambda response: response.url.endswith(SETTINGS)
                                          and response.request.method == "POST") as restored:
                    page.get_by_role("button", name="Turn master switch on").click()
                self.assertEqual(restored.value.status, 200)
                run_cli("snapshot", denied=True)
                redemption.enter_context(serve_redemption(active, redemption_path))
                observations("CobaltA", (True, False))
                page.evaluate("window.dispatchEvent(new Event('focus'))")
                expect(shield).to_have_attribute("aria-label", "Sanitizer: Protected")
                context.close()
            finally:
                browser.close()
