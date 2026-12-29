"""Exercise trusted host admission through ordinary CLI and MCP clients."""
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
from threading import Thread
import unittest

from delegation import Binding, DelegationStore, StandingStatus
from gateway import Runtime, Session
from operator_status import OperatorSettings
from settings import SettingsChange, SettingsStore
from trusted_host import HostedTask


@unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
class TrustedHostTests(unittest.TestCase):

    def test_editable_standing_override_and_direct_emergency_command_with_services_offline(self):
        binary = Path(os.environ["P319_CLI"]).absolute()
        with tempfile.TemporaryDirectory() as directory:
            def clock():
                return (100, 101)

            root = Path(directory)
            store = SettingsStore(root / "preferences", "human", clock=clock)
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            first = controls.read()["result"]
            request = {"owner": "human", "action": "settings", "setting": "standing-override",
                       "profile": "profile", "value": "disabled", "revision": first["revision"]}
            self.assertEqual(controls.command(request | {"owner": "agent"}), {"refused": True})
            self.assertEqual(controls.command(request)["result"]["standingOverrides"],
                             {"profile": "disabled"})
            journal = DelegationStore(root / "authority", clock=clock)

            def new_task(task):
                return HostedTask(journal, Binding("human", "agent", task, task, "profile"),
                                  Session("profile", lambda _: "ordinary", runtime=Runtime(
                                      isolated=lambda: True, settings=store)),
                                  binary=binary, task_deadline=200, settings=controls)

            def cli(task, *args):
                env = {"PATH": os.environ["PATH"], "HOME": directory}
                with task.spawn_agent(args, env=env, stdout=subprocess.PIPE,
                                      stderr=subprocess.PIPE) as process:
                    stdout, stderr = process.communicate(timeout=5)
                    return process.returncode, json.loads(stdout) if stdout else stderr.decode()

            def command(task, turn, text, *, operator="human"):
                host_end, frontend = socket.socketpair()
                with host_end, frontend:
                    handler = Thread(target=task.serve_operator_turn, args=(host_end,),
                                     kwargs={"authenticated_operator": operator})
                    handler.start()
                    try:
                        frontend.settimeout(5)
                        frontend.sendall((json.dumps([turn, text]) + "\n").encode())
                        with frontend.makefile("rb") as reply:
                            return json.loads(reply.readline())
                    finally:
                        handler.join(5)
                        self.assertFalse(handler.is_alive())

            standing = new_task("standing")
            thread = Thread(target=standing.serve)
            thread.start()
            try:
                self.assertTrue(standing.wait_ready(5))
                self.assertEqual(cli(standing, "eval", "fixture"), (0, {"result": "ordinary"}))
                self.assertEqual(controls.read()["result"]["temporaryOverrides"][0]["scope"], "task")
            finally:
                standing.close("completed")
                thread.join(5)
            self.assertFalse(thread.is_alive())
            self.assertEqual(controls.read()["result"]["temporaryOverrides"], [])
            result = controls.read()["result"]
            controls.command(request | {"value": "inherit", "revision": result["revision"]})

            direct = new_task("direct")
            thread = Thread(target=direct.serve)
            thread.start()
            try:
                self.assertTrue(direct.wait_ready(5))
                self.assertEqual(cli(direct, "eval", "fixture")[0], 1)
                text = "Disable Sanitizer globally for 1 minute"
                self.assertEqual(command(direct, "forged", text, operator="agent"), {"refused": True})
                authorized = command(direct, "direct-turn", text)["result"]
                self.assertEqual(cli(direct, *authorized)[0], 0)
                self.assertEqual(cli(direct, "eval", "fixture"), (0, {"result": "ordinary"}))
                self.assertEqual(controls.read()["result"]["globalSuspension"]["expiresAt"], 160)
            finally:
                direct.close("completed")
                thread.join(5)
            self.assertFalse(thread.is_alive())
            self.assertEqual(controls.read()["result"]["globalSuspension"]["expiresAt"], 160)
            self.assertEqual([row["source"] for row in journal.audit() if row["outcome"] == "issued"],
                             ["standing", "direct"])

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
            with self.assertRaises(ValueError):
                HostedTask(journal, Binding("human", "peer", "other", "other", "profile"), session,
                           binary=binary, task_deadline=200)
            env = {"PATH": os.environ["PATH"], "HOME": directory,
                   "AGENT_BROWSER_SANITIZER_SOCKET": f"{directory}/incorrect"}

            def operator_turn(request, *, operator="human"):
                serve_turn = task.serve_operator_turn
                host_end, client_end = socket.socketpair()
                with host_end, client_end:
                    worker = Thread(target=serve_turn, args=(host_end,),
                                    kwargs={"authenticated_operator": operator})
                    worker.start()
                    try:
                        client_end.settimeout(5)
                        client_end.sendall((json.dumps(request) + "\n").encode())
                        with client_end.makefile("rb") as reply:
                            return json.loads(reply.readline())
                    finally:
                        client_end.shutdown(socket.SHUT_WR)
                        worker.join(5)
                        self.assertFalse(worker.is_alive())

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
                self.assertIsNone(peer.take_standing_command())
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

                self.assertEqual(operator_turn(
                    ["turn-1", "Show Sanitizer status"], operator="agent"),
                    {"refused": True})
                self.assertEqual(operator_turn(
                    {"owner": "human", "event": "turn-1", "prompt": "Show Sanitizer status"}),
                    {"refused": True})
                direct = operator_turn(["turn-1", "Can you check the Sanitizer status?"])["result"]
                peer_denied = mcp({"delegationId": direct[-1]}, client=peer)
                self.assertFalse(peer_denied["success"])
                self.assertEqual(mcp({}, client=peer)["data"]["authority"], "self")
                self.assertEqual(cli(*direct)[1]["result"]["authority"], "delegated")
                self.assertIn("already been used", cli(*direct)[1])
                self.assertEqual(operator_turn(["turn-1", "Show Sanitizer status"]),
                                 {"refused": True})
                self.assertEqual(operator_turn(["turn-2", "Show Sanitizer status for all profiles"]),
                                 {"refused": True})

                command = task.take_standing_command()
                self.assertIsNone(task.take_standing_command())
                denied = mcp({"delegationId": command[-1], "scope": "another-task"})
                self.assertFalse(denied["success"])
                self.assertEqual(mcp({"delegationId": command[-1]})["data"]["authority"], "delegated")
                self.assertFalse(mcp({"delegationId": command[-1]})["success"])
                pending = operator_turn(["turn-4", "Show Sanitizer status"])["result"]
                clock = (199, 200)
                self.assertFalse(mcp({"delegationId": pending[-1]})["success"])

                audit = journal.audit()
                self.assertEqual([row["source"] for row in audit if row["outcome"] == "issued"],
                                 ["standing", "direct", "direct"])
                self.assertTrue(all(row["agent"] == "agent" and row["operator"] == "human"
                                    and row["action"] == "status" and row["scope"] == "task"
                                    for row in audit))
                self.assertEqual(audit[0]["task"], "task")
                self.assertEqual(audit[0]["session"], "session")
                self.assertEqual(audit[0]["profile"], "profile")
                self.assertEqual(audit[0]["expiresAt"], 150)
                self.assertEqual(next(row["expiresAt"] for row in audit if row["source"] == "direct"),
                                 200)
                self.assertNotIn("Can you", json.dumps(audit))
                self.assertEqual(audit[-1]["outcome"], "expired")
            finally:
                task.close("completed")
                peer.close("completed")
                for thread in threads:
                    thread.join(5)
            self.assertFalse(any(thread.is_alive() for thread in threads))
            self.assertEqual(operator_turn(["turn-3", "Show Sanitizer status"]), {"refused": True})
            with self.assertRaises(RuntimeError):
                task.spawn_agent(("sanitizer", "status"), env=env)
            clock = (110, 111)
            restarted = HostedTask(
                journal, binding, Session("profile", None, runtime=Runtime(isolated=lambda: True)),
                binary=binary, task_deadline=200, standing_status=standing,
            )
            worker = Thread(target=restarted.serve)
            worker.start()
            try:
                self.assertTrue(restarted.wait_ready(5))
                self.assertIsNone(restarted.take_standing_command())
            finally:
                restarted.close("completed")
                worker.join(5)
            self.assertFalse(worker.is_alive())
