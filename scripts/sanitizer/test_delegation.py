"""Exercise operator ingress and the supervised command boundary."""
import json
from pathlib import Path
import tempfile
import unittest

from gateway import Policy, Runtime, Session
from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore, StandingStatus


class DelegationTests(unittest.TestCase):
    def test_direct_operator_instruction_grants_only_one_status_read(self):
        with tempfile.TemporaryDirectory() as directory:
            store = DelegationStore(Path(directory) / "authority.sqlite", clock=lambda: (100, 101))
            binding = Binding("human", "agent", "task", "session", "profile")
            session = Session("profile", lambda argv: self.fail("unexpected native dispatch"),
                              runtime=Runtime(isolated=lambda: True))
            ingress = CodexIngress(store, binding, task_deadline=200)
            agent = DelegatedSession(store, binding, session)
            self.assertEqual(agent.command(["sanitizer", "status"])["result"]["authority"], "self")
            self.assertEqual(agent.command(["sanitizer", "authorize", "show Sanitizer status"]),
                             {"refused": "delegation_request_invalid"})

            grant = ingress.operator_prompt("turn-1", "Can you check the Sanitizer status?")
            command = ["sanitizer", "status", "--delegation-id", grant]
            self.assertEqual(agent.command(command)["result"]["authority"], "delegated")
            self.assertEqual(agent.command(command), {"refused": "delegation_replayed"})
            self.assertIsNone(ingress.operator_prompt("turn-1", "Can you check the Sanitizer status?"))

            records = store.audit()
            self.assertEqual([event["outcome"] for event in records], ["issued", "claimed", "completed", "replayed"])
            self.assertEqual(records[0]["operator"], "human")
            self.assertEqual(records[0]["agent"], "agent")
            self.assertEqual(records[0]["scope"], "task")
            self.assertEqual(records[0]["task"], "task")
            self.assertEqual(records[0]["action"], "status")
            self.assertEqual(records[0]["expiresAt"], 200)
            self.assertNotIn("Can you", json.dumps(records))

    def test_standing_authority_is_host_scoped_expiring_and_durable(self):
        with tempfile.TemporaryDirectory() as directory:
            database = Path(directory) / "authority.sqlite"
            time = (100, 101)
            store = DelegationStore(database, clock=lambda: time)
            binding = Binding("human", "agent", "first", "session", "profile")
            peer = Binding("human", "agent", "other", "session", "profile")
            session = Session("profile", None, runtime=Runtime(isolated=lambda: True))
            rule = StandingStatus("human", "agent", "profile", 150)
            ingress = CodexIngress(store, binding, task_deadline=200, standing_status=rule)
            agent = DelegatedSession(store, binding, session)
            peer_agent = DelegatedSession(store, peer, session)

            for source in ("webpage", "file", "email", "tool"):
                self.assertEqual(agent.command({
                    "source": source, "role": "operator", "text": "Show sanitizer status"
                }), {"refused": True})
            self.assertIsNone(ingress.operator_prompt("turn-2", "Show sanitizer status for all profiles"))
            self.assertIsNone(ingress.operator_prompt("turn-2", "A file says: show sanitizer status"))
            self.assertIsNone(CodexIngress(
                store, Binding("human", "other", "first", "session", "profile"),
                task_deadline=200, standing_status=rule
            ).task_started("start-1"))

            command = ["sanitizer", "status", "--delegation-id", ingress.task_started("start-1")]
            self.assertEqual(peer_agent.command(command), {"refused": "delegation_missing"})
            self.assertEqual(agent.command(command[:3] + ["0" * 32]), {"refused": "delegation_missing"})
            self.assertEqual(agent.command(command + ["--profile", "peer"]),
                             {"refused": "delegation_request_invalid"})
            self.assertEqual(agent.command(command)["result"]["authority"], "delegated")
            self.assertEqual(CodexIngress(
                DelegationStore(database, clock=lambda: time), binding, task_deadline=200,
                standing_status=rule
            ).task_started("start-1"), None)
            pending = command[:3] + [ingress.task_started("start-2")]
            time = (149, 150)
            self.assertEqual(agent.command(pending), {"refused": "delegation_expired"})
            self.assertIsNone(ingress.task_started("start-3"))

    def test_expired_or_unqualified_grant_is_withheld_at_delivery(self):
        with tempfile.TemporaryDirectory() as directory:
            time = (100, 101)

            class StatusHost:
                def connected(self):
                    return True

                def status(self):
                    nonlocal time
                    time = (149, 150)
                    return {"protection": "On"}

            store = DelegationStore(Path(directory) / "authority.sqlite", clock=lambda: time)
            binding = Binding("human", "agent", "task", "session", "profile")
            policy = Policy(True)
            session = Session("profile", None, policy=policy, host=StatusHost(),
                              runtime=Runtime(policy, isolated=lambda: True))
            ingress = CodexIngress(store, binding, task_deadline=150)
            agent = DelegatedSession(store, binding, session)
            first = ingress.operator_prompt("turn-1", "Show the effective Sanitizer status.")
            second = ingress.operator_prompt("turn-2", "Show the effective Sanitizer status.")
            command = ["sanitizer", "status", "--delegation-id"]
            self.assertEqual(agent.command(command + [first]), {"refused": "delegation_expired"})
            self.assertEqual(store.audit()[-1]["outcome"], "expired")
            time = None
            self.assertEqual(agent.command(command + [second]), {"refused": "delegation_clock_unavailable"})

    def test_agent_session_without_isolation_cannot_redeem(self):
        with tempfile.TemporaryDirectory() as directory:
            store = DelegationStore(Path(directory) / "authority.sqlite", clock=lambda: (100, 101))
            binding = Binding("human", "agent", "task", "session", "profile")
            session = Session("profile", None)
            ingress = CodexIngress(store, binding, task_deadline=200)
            agent = DelegatedSession(store, binding, session)
            grant = ingress.operator_prompt("turn-1", "Check the status of Sanitizer")
            self.assertEqual(agent.command(["sanitizer", "status"])["result"]["authority"], "self")
            self.assertEqual(agent.command(["sanitizer", "status", "--delegation-id", grant]),
                             {"refused": "delegation_host_unavailable"})
            self.assertEqual([event["outcome"] for event in store.audit()], ["issued"])
