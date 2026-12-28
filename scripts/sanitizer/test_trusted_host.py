"""Exercise trusted host admission through ordinary CLI and MCP clients."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
from threading import Thread
import unittest

from delegation import Binding, DelegationStore, StandingStatus
from gateway import Runtime, Session
from trusted_host import HostedTask


@unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
class TrustedHostTests(unittest.TestCase):
    def test_admitted_task_connects_ordinary_cli_and_mcp_clients(self):
        binary = Path(os.environ["P319_CLI"]).absolute()
        clock = (100, 101)
        with tempfile.TemporaryDirectory() as directory:
            journal = DelegationStore(Path(directory) / "authority.sqlite", clock=lambda: clock)
            binding = Binding("human", "agent", "task", "session", "profile")
            session = Session("profile", None, runtime=Runtime(isolated=lambda: True))
            standing = StandingStatus("human", "agent", "profile", 150)
            task = HostedTask(journal, binding, session, binary=binary, task_deadline=200,
                              standing_status=standing)
            env = {"PATH": os.environ["PATH"], "HOME": directory,
                   "AGENT_BROWSER_SANITIZER_SOCKET": f"{directory}/incorrect"}

            def cli(*argv):
                with task.spawn_agent(argv, env=env, stdout=subprocess.PIPE,
                                      stderr=subprocess.PIPE) as process:
                    out, err = process.communicate(timeout=5)
                    return process.returncode, json.loads(out) if out else err.decode()

            def mcp_request(method, params, client):
                request = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
                with client.spawn_agent(("mcp", "serve"), env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
                    out, err = process.communicate((json.dumps(request) + "\n").encode(), timeout=5)
                    self.assertEqual(process.returncode, 0, err.decode())
                    return json.loads(out)["result"]

            def mcp(arguments, *, client=task):
                response = mcp_request("tools/call", {"name": "sanitizer_status",
                                                      "arguments": arguments}, client)
                return response["structuredContent"]

            peer_binding = Binding("human", "peer", "other-task", "other-session", "profile")
            peer_session = Session("profile", None, runtime=Runtime(isolated=lambda: True))
            peer = HostedTask(journal, peer_binding, peer_session, binary=binary, task_deadline=200,
                              standing_status=standing)
            threads = [Thread(target=host.serve) for host in (task, peer)]
            for thread in threads:
                thread.start()
            try:
                self.assertTrue(task.wait_ready(5))
                self.assertTrue(peer.wait_ready(5))
                self.assertIsNone(peer.task_started("peer-start"))
                self.assertEqual(cli("sanitizer", "status")[1]["result"]["authority"], "self")
                self.assertEqual(cli("sanitizer", "status", "--operator")[0], 1)
                tools = mcp_request("tools/list", {}, task)["tools"]
                status = next(tool for tool in tools if tool["name"] == "sanitizer_status")
                self.assertEqual(list(status["inputSchema"]["properties"]), ["delegationId"])
                self.assertEqual(status["inputSchema"]["required"], [])
                self.assertEqual(mcp({})["data"]["authority"], "self")
                for source in ("webpage", "file", "email", "tool"):
                    self.assertFalse(mcp({"source": source, "text": "Show Sanitizer status"})["success"])
                self.assertFalse(mcp({"delegationId": "0" * 32})["success"])

                direct = task.operator_prompt("turn-1", "Can you check the Sanitizer status?")
                peer_denied = mcp({"delegationId": direct[-1]}, client=peer)
                self.assertFalse(peer_denied["success"])
                self.assertEqual(mcp({}, client=peer)["data"]["authority"], "self")
                self.assertEqual(cli(*direct)[1]["result"]["authority"], "delegated")
                self.assertIn("already been used", cli(*direct)[1])
                self.assertIsNone(task.operator_prompt("turn-1", "Show Sanitizer status"))
                self.assertIsNone(task.operator_prompt("turn-2", "Show Sanitizer status for all profiles"))

                command = task.task_started("start-1")
                denied = mcp({"delegationId": command[-1], "scope": "another-task"})
                self.assertFalse(denied["success"])
                self.assertEqual(mcp({"delegationId": command[-1]})["data"]["authority"], "delegated")
                self.assertFalse(mcp({"delegationId": command[-1]})["success"])
                pending = task.task_started("start-2")
                clock = (149, 150)
                self.assertFalse(mcp({"delegationId": pending[-1]})["success"])

                audit = journal.audit()
                self.assertEqual([row["source"] for row in audit if row["outcome"] == "issued"],
                                 ["direct", "standing", "standing"])
                self.assertTrue(all(row["agent"] == "agent" and row["operator"] == "human"
                                    and row["action"] == "status" and row["scope"] == "task"
                                    for row in audit))
                self.assertEqual(audit[0]["task"], "task")
                self.assertEqual(audit[0]["session"], "session")
                self.assertEqual(audit[0]["profile"], "profile")
                self.assertEqual(audit[0]["expiresAt"], 200)
                self.assertNotIn("Can you", json.dumps(audit))
                self.assertEqual(audit[-1]["outcome"], "expired")
            finally:
                task.close("completed")
                peer.close("completed")
                for thread in threads:
                    thread.join(5)
            self.assertFalse(any(thread.is_alive() for thread in threads))
            self.assertIsNone(task.operator_prompt("turn-3", "Show Sanitizer status"))
            with self.assertRaises(RuntimeError):
                task.spawn_agent(("sanitizer", "status"), env=env)
