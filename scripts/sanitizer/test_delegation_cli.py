"""No-launch CLI checks using disposable supervisor channels and a branch binary."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import unittest

from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore, serve_operator_cli
from gateway import Runtime, Session, serve


@unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
class DelegationCliTests(unittest.TestCase):
    def test_agent_and_operator_cli_have_separate_authority(self):
        binary = os.environ["P319_CLI"]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "agent"
            env = {"PATH": os.environ["PATH"], "HOME": directory}
            agent_env = {**env, "AGENT_BROWSER_SANITIZER_SOCKET": str(path)}
            session = Session("profile", None, runtime=Runtime(isolated=lambda: True))
            store = DelegationStore(Path(directory) / "authority.sqlite", clock=lambda: (100, 101))
            binding = Binding("human", "agent", "task", "session", "profile")
            agent = DelegatedSession(store, binding, session)
            stop = threading.Event()
            ready = threading.Event()
            server = threading.Thread(target=serve, args=(path, agent, stop), kwargs={"ready": ready})
            server.start()

            def run(*args, environment=env, stdin=subprocess.DEVNULL):
                return subprocess.run([binary, "sanitizer", "status", *args], env=environment,
                                      stdin=stdin, capture_output=True, text=True, timeout=5)

            try:
                self.assertTrue(ready.wait(5))
                host = CodexIngress(store, binding, task_deadline=200)
                grant = host.operator_prompt("turn-1", "Is Sanitizer enabled?")
                own = run(environment=agent_env)
                self.assertEqual(own.returncode, 0, own.stderr)
                self.assertEqual(json.loads(own.stdout)["result"]["authority"], "self")
                delegated = run("--delegation-id", grant, environment=agent_env)
                self.assertEqual(delegated.returncode, 0, delegated.stderr)
                self.assertEqual(json.loads(delegated.stdout)["result"]["authority"], "delegated")
                replayed = run("--delegation-id", grant, environment=agent_env)
                self.assertEqual(replayed.returncode, 1)
                self.assertIn("already been used", replayed.stderr)
                self.assertEqual(run("--operator", environment=agent_env).returncode, 1)
                self.assertEqual(run("--operator").returncode, 1)
                discovery = run()
                self.assertEqual(discovery.returncode, 0, discovery.stderr)
                report = json.loads(discovery.stdout)["result"]
                self.assertEqual(report["effectivePolicy"], "unresolved")
                self.assertEqual(report["installation"], "unconfigured")
                self.assertNotIn("authority", report)
                self.assertEqual(run("--delegation-id", "fake").returncode, 1)

                control, frontend = socket.socketpair()
                with control, frontend:
                    operator_host = threading.Thread(target=serve_operator_cli, args=(control, session))
                    operator_host.start()
                    try:
                        operator = run("--operator", stdin=frontend)
                    finally:
                        frontend.close()
                        operator_host.join(5)
                self.assertEqual(operator.returncode, 0, operator.stderr)
                self.assertEqual(json.loads(operator.stdout)["result"]["authority"], "operator")
            finally:
                stop.set()
                server.join(5)
