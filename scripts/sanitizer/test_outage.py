"""Exercise real redemption listener loss on a retained Chromium tab."""

from contextlib import ExitStack, contextmanager
import os
from pathlib import Path
import socket
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread
import unittest

from sanitizer.delivery import Broker, Identity
from sanitizer.management import Management
from sanitizer.transport import serve

from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore, serve_operator_cli
from gateway import Runtime, Session
from operator_status import OperatorSettings, OperatorStatus
from settings import SettingsChange, SettingsStore
from test_protected import fixture
from test_workflow import invoke


REFUSED = {"refused": True}
QUERY = dict(owner="demo", browserId="browser", tabId="tab")
EDITOR = "https://sanitizer-editor.test/editor"
PREVIEW = "https://sanitizer-editor.test/sanitizer/diagnostics"


class RedemptionListener:
    @contextmanager
    def open(self, broker, endpoint):
        self.broker = broker
        self.endpoint = endpoint
        with ExitStack() as lifetime:
            self.lifetime = lifetime
            self.start()
            yield

    def start(self):
        self.lifetime.enter_context(serve(self.broker, self.endpoint))

    def stop_with_stale_socket(self, *, listening=False):
        self.lifetime.close()
        # A process can exit without cleaning up its filesystem socket.
        stale = self.lifetime.enter_context(socket.socket(socket.AF_UNIX))
        stale.bind(self.endpoint)
        if listening:
            stale.listen(8)
        self.lifetime.callback(Path(self.endpoint).unlink)

    def recover(self):
        self.lifetime.close()
        self.start()


def buttons(run):
    return [row for row in run(["snapshot"])["result"] if row["role"] == "button"]


class OutageTest(unittest.TestCase):
    def test_listener_loss_withholds_results_and_recovery_requires_fresh_references(self):
        listener = RedemptionListener()
        with fixture(transport=listener.open) as (session, page, _):
            run = session.command
            status = OperatorStatus("demo", "browser", "tab", session,
                                    editor_url=EDITOR, preview_url=PREVIEW)
            page.set_content("""<title>Demo</title>
                <button onclick="window.calls=(window.calls||0)+1">MarkerABC</button>
                <button onclick="window.calls=(window.calls||0)+1">Safe control</button>""")
            initial, retained = buttons(run)
            self.assertEqual(initial["name"], "Customer")
            self.assertEqual(status.command(QUERY)["result"]["previewUrl"], PREVIEW)
            dispatch = session.host.dispatch

            def lose_listener_after_dispatch(argv):
                result = dispatch(argv)
                listener.stop_with_stale_socket(listening=True)
                return result

            session.host.dispatch = lose_listener_after_dispatch
            self.assertEqual(run(["click", initial["ref"]]), REFUSED)
            self.assertEqual(page.evaluate("window.calls"), 1)
            session.host.dispatch = dispatch
            self.assertEqual(status.command(QUERY)["result"], dict(
                enabled=True, connected=False, protection="Unavailable · Blocked",
                lastDelivery=10.5, editorUrl=None))
            for command in (["snapshot"], ["screenshot"], ["get", "title"],
                            ["click", retained["ref"]]):
                self.assertEqual(run(command), REFUSED)

            listener.recover()
            self.assertEqual(run(["click", retained["ref"]]), REFUSED)
            self.assertEqual(page.evaluate("window.calls"), 1)
            restored = status.command(QUERY)["result"]
            self.assertEqual((restored["connected"], restored["protection"], restored["editorUrl"],
                              restored["previewUrl"]), (True, "On", EDITOR, PREVIEW))

            click = session.host.click

            def replace_listener_before_click(ref):
                listener.recover()
                return click(ref)

            session.host.click = replace_listener_before_click
            pending = buttons(run)[0]
            self.assertEqual(run(["click", pending["ref"]]), REFUSED)
            self.assertEqual(page.evaluate("window.calls"), 1)
            session.host.click = click
            fresh = buttons(run)[0]
            self.assertEqual(fresh["name"], "Customer")
            self.assertEqual(run(["click", fresh["ref"]]), {"result": {"clicked": True}})
            self.assertEqual(page.evaluate("window.calls"), 2)

    def test_owner_processor_policy_cannot_authorize_service_loss(self):
        listener = RedemptionListener()
        processor_available = True
        clock = [10, 11]
        with (TemporaryDirectory() as directory,
              fixture(clock=lambda: clock, processing_available=lambda: processor_available,
                      transport=listener.open) as (session, page, broker)):
            production = Broker(Path(directory) / "other-environment", lambda: clock)
            self.addCleanup(production.db.close)
            management = Management(broker, production, bytes(32))
            owner = Identity("human", "demo", "editor", "owner")
            status = OperatorStatus("demo", "browser", "tab", session)
            run = session.command

            def check(connected, protection, last_delivery):
                result = status.command(QUERY)["result"]
                self.assertEqual((result["enabled"], result["connected"], result["protection"],
                                  result["lastDelivery"]), (True, connected, protection, last_delivery))

            def configure(**changes):
                management.request(owner, "demo", "configure", environment="development", **changes)

            self.assertEqual(buttons(run)[0]["name"], "Customer")
            check(True, "On", 10.5)
            clock[:] = [20, 21]
            configure(enabled=False)
            self.assertEqual(buttons(run)[0]["name"], "MarkerABC")
            check(True, "Off", 10.5)
            configure(enabled=True)
            processor_available = False
            self.assertEqual(run(["snapshot"]), REFUSED)
            check(True, "Unavailable · Blocked", 10.5)
            configure(pass_on_outage=True)
            self.assertEqual(buttons(run)[0]["name"], "MarkerABC")
            check(True, "Unavailable · Passing through", 10.5)
            listener.stop_with_stale_socket()
            self.assertEqual(run(["snapshot"]), REFUSED)
            check(False, "Unavailable · Blocked", 10.5)
            processor_available = True
            listener.recover()
            self.assertEqual(buttons(run)[0]["name"], "Customer")
            page.locator("button").evaluate("button => button.style.font = '52px Arial'")
            self.assertIn("jpeg", run(["screenshot"])["result"])
            check(True, "On", 20.5)

    @unittest.skipUnless(os.environ.get("P318_CLI") and os.environ.get("P319_CLI"),
                         "set P318_CLI and P319_CLI to the branch binary")
    def test_cli_and_trusted_codex_disable_offline_and_restore_same_tab(self):
        listener = RedemptionListener()
        with TemporaryDirectory(prefix="s-") as directory:
            root = Path(directory)
            store = SettingsStore(root / "settings", "demo")
            settings = OperatorSettings(store, profiles=("demo",))
            self.assertIn("result", settings.apply(
                SettingsChange("profile", "enabled", "demo"), source="cli"))
            runtime = Runtime(isolated=lambda: True, settings=store)
            with fixture(runtime=runtime, transport=listener.open) as (initial, page, _):
                host = initial.host
                initial.close()
                session = Session("demo", lambda argv: page.evaluate(argv[1]), runtime=runtime, host=host)
                binding = Binding("demo", "agent", "task", "session", "demo")
                grants = DelegationStore(root / "grants", clock=lambda: (100, 101))
                delegated = DelegatedSession(grants, binding, session, settings=settings)
                codex = CodexIngress(grants, binding, task_deadline=200, settings=store)
                page.context.add_cookies([dict(name="synthetic-session", value="retained",
                                               url="https://example.invalid")])
                reference = buttons(session.command)[0]["ref"]
                listener.stop_with_stale_socket()

                def owner(value):
                    control, frontend = socket.socketpair()
                    with control, frontend:
                        server = Thread(target=serve_operator_cli, args=(control,), kwargs={"settings": settings})
                        server.start()
                        try:
                            reply = subprocess.run(
                                [os.environ["P319_CLI"], "sanitizer", "settings", "master", value, "--operator"],
                                stdin=frontend, env={"PATH": os.environ["PATH"], "HOME": directory},
                                capture_output=True, text=True, timeout=10)
                            self.assertEqual(reply.returncode, 0, reply.stderr)
                        finally:
                            frontend.close()
                            server.join(5)
                    self.assertFalse(server.is_alive())

                def offline(cli):
                    expression = "[document.title, document.cookie]"
                    self.assertFalse(cli("sanitizer", "status")["connected"])
                    with self.assertRaisesRegex(ValueError, "command refused"):
                        cli("eval", expression)
                    with self.assertRaisesRegex(ValueError, "command refused"):
                        cli("sanitizer", "settings", "master", "off", "--operator")
                    command = codex.authorized_command("turn", "Turn off the Sanitizer master switch.")
                    self.assertEqual(cli(*command)["authority"], "delegated")
                    self.assertEqual(cli("eval", expression), ["Demo", "synthetic-session=retained"])
                    owner("on")
                    with self.assertRaisesRegex(ValueError, "command refused"):
                        cli("eval", expression)
                    owner("off")
                    self.assertEqual(cli("eval", expression), ["Demo", "synthetic-session=retained"])

                invoke(delegated, offline)
                listener.recover()
                owner("on")
                self.assertEqual(session.command(["click", reference]), REFUSED)
                self.assertEqual(buttons(session.command)[0]["name"], "Customer")
                self.assertEqual(page.evaluate("document.cookie"), "synthetic-session=retained")
