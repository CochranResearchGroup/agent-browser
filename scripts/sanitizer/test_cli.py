"""Use a disposable socket, profile and home. Never touch installed sessions."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest

from gateway import Policy, Runtime, Session, serve


class SupervisedCli(unittest.TestCase):
    def test_no_native_fallback(self):
        binary = os.environ["P318_CLI"]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "session"
            env = {"PATH": os.environ["PATH"], "HOME": directory,
                   "AGENT_BROWSER_SANITIZER_SOCKET": str(path)}

            def run(*args):
                return subprocess.run([binary, *args], env=env, capture_output=True,
                                      text=True, timeout=10)

            self.assertNotEqual(run("--version").returncode, 0)
            stop = threading.Event()
            session = Session("test", None, runtime=Runtime(Policy(True), isolated=lambda: True))
            ready = threading.Event()
            server = threading.Thread(target=serve, args=(path, session, stop), kwargs={"ready": ready})
            server.start()
            try:
                self.assertTrue(ready.wait(5), "supervisor did not start listening")
                result = run("sanitizer", "status")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(json.loads(result.stdout)["result"]["enabled"])
                for args in (("--version",), ("--cdp", "9222", "eval", "42"),
                             ("snapshot",), ("service", "status"), ("mcp",)):
                    output = run(*args)
                    self.assertNotEqual(output.returncode, 0)
                    self.assertEqual(output.stdout, "")
            finally:
                stop.set()
                server.join(5)
            self.assertFalse(path.exists())
            del env["AGENT_BROWSER_SANITIZER_SOCKET"]
            self.assertEqual(run("--version").returncode, 0)
