"""Exercise the private operator and agent command seams with synthetic originals."""
import json
import os
import socket
import subprocess
from threading import Event, Thread
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore
from gateway import Policy, Session
from incidents import IncidentRuntime
from trusted_host import HostedTask


class OriginalAccessTest(unittest.TestCase):
    def setUp(self):
        self.directory = self.enterContext(TemporaryDirectory(
            dir=os.environ.get("P319_ORIGINAL_TEST_ROOT")
        ))
        self.now = (100, 101)
        self.store = DelegationStore(Path(self.directory) / "authority.sqlite", clock=lambda: self.now)
        self.binding = Binding("human", "agent", "task", "session", "profile")
        self.session = Session("profile", lambda _: {"sanitized": "masked"},
                               runtime=IncidentRuntime(isolated=lambda: True))
        self.agent = DelegatedSession(self.store, self.binding, self.session, task_deadline=150)
        self.ingress = CodexIngress(self.store, self.binding, task_deadline=150, original_source=self.agent)
        self.allowed = True
        self.current = True

    def offer(self, value):
        return self.agent.offer_original(value, current=lambda: self.current,
                                         authorize=lambda recipient: self.allowed)

    def grant(self, target, *, team=False):
        suffix = " to the task team" if team else ""
        return self.ingress.authorized_command(
            f"turn-{target}", f"Grant access to original {target}{suffix}"
        )

    def test_original_grant_releases_only_the_exact_original_to_its_bound_agent(self):
        original = self.offer({"text": "SyntheticOriginal"})
        other = self.offer({"text": "DifferentOriginal"})
        command = self.grant(original)
        self.assertEqual(self.agent.command(command), {
            "result": {"text": "SyntheticOriginal"},
        })
        self.assertIn("refused", self.agent.command([*command[:2], other, *command[3:]]))
        self.assertEqual(self.agent.command(["snapshot"]), {"result": {"sanitized": "masked"}})
        self.assertNotIn("SyntheticOriginal", json.dumps(self.store.audit()))
        self.assertNotIn(original, json.dumps(self.store.audit()))
        self.assertEqual(self.store.audit()[-1]["action"], "original-access")
        self.assertEqual(self.store.audit()[-1]["outcome"], "authorized-delivery")

    def test_team_requires_explicit_inclusion_active_lineage_and_independent_access(self):
        def descendant(name, parent):
            return DelegatedSession(
                self.store, Binding("human", name, "task", f"session-{name}", "profile"),
                Session("profile", None, runtime=runtime), settings=settings, parent=parent, task_deadline=145,
            )

        from operator_status import OperatorSettings
        from settings import SettingsStore

        settings = OperatorSettings(SettingsStore(Path(self.directory) / "settings.sqlite",
                                                   "human", clock=lambda: self.now), profiles=("profile",))
        runtime = IncidentRuntime(isolated=lambda: True, settings=settings.store)
        self.session = Session("profile", None, runtime=runtime)
        self.agent = DelegatedSession(self.store, self.binding, self.session, settings=settings, task_deadline=150)
        self.ingress = CodexIngress(self.store, self.binding, task_deadline=150, original_source=self.agent)
        child = descendant("child", self.agent)
        grandchild = descendant("grandchild", child)
        peer = descendant("peer", None)
        named = self.grant(self.offer("named-original"))
        team = self.grant(self.offer("team-original"), team=True)
        self.assertIn("refused", child.command(named))
        self.assertIn("refused", peer.command(team))
        self.assertEqual(child.command(team), {"result": "team-original"})
        self.assertEqual(grandchild.command(team), {"result": "team-original"})
        record = self.store.audit()[-1]
        self.assertEqual((record["agent"], record["session"]), ("grandchild", "session-grandchild"))
        self.now = (144, 145)
        self.assertIn("refused", grandchild.command(team))
        self.assertEqual(self.agent.command(team), {"result": "team-original"})
        self.now = (100, 101)
        self.allowed = False
        self.assertIn("refused", child.command(team))
        self.allowed = True
        child.task_finished("cancelled")
        self.assertIn("refused", child.command(team))
        self.assertIn("refused", grandchild.command(team))
        self.assertEqual(self.agent.command(team), {"result": "team-original"})
        self.assertTrue(self.ingress.revoke_original(team[-1]))
        self.assertIn("refused", self.agent.command(team))
        self.assertIn("refused", descendant("late", self.agent).command(team))

    def test_stale_expired_wrong_task_and_configuration_only_are_refused(self):
        original = self.offer("private-synthetic")
        command = self.grant(original)
        unrelated = DelegatedSession(
            self.store, Binding("human", "agent", "different-task", "session", "profile"),
            Session("profile", None, runtime=IncidentRuntime(isolated=lambda: True)), task_deadline=150,
        )
        self.assertIn("refused", unrelated.command(command))
        authority = self.store.issue(self.binding, "settings:global:off", "direct",
                                     "configuration", 150, decision=1)
        self.assertIn("refused", self.agent.command([*command[:-1], authority]))
        self.current = False
        self.assertIn("refused", self.agent.command(command))
        self.current = True
        self.now = (149, 150)
        self.assertIn("refused", self.agent.command(command))

    def test_revocation_is_rechecked_if_original_admission_is_in_progress(self):
        started = Event()
        release = Event()
        done = []

        def permission(_):
            started.set()
            return release.wait(5)

        original = self.agent.offer_original("pending-original", current=lambda: True,
                                             authorize=permission)
        command = self.grant(original)
        worker = Thread(target=lambda: done.append(self.agent.command(command)))
        worker.start()
        try:
            self.assertTrue(started.wait(5))
            self.assertTrue(self.ingress.revoke_original(command[-1]))
        finally:
            release.set()
            worker.join(5)
        self.assertFalse(worker.is_alive())
        self.assertEqual(done, [{"refused": "delegation_original_unavailable"}])
        self.assertNotIn("pending-original", json.dumps(self.store.audit()))

    def test_trusted_broker_exposure_revokes_originals_and_fences_ordinary_delivery(self):
        from test_protected import fixture

        runtime = IncidentRuntime(Policy(True), isolated=lambda: True)
        with fixture(runtime=runtime) as (session, page, broker):
            binding = Binding("demo", "agent", "task", "session", "demo")
            agent = DelegatedSession(self.store, binding, session, task_deadline=150)
            ingress = CodexIngress(self.store, binding, task_deadline=150, original_source=agent)

            with session.host.target() as (_, exact, check):
                body = page.locator("body").inner_text()
                check()

            def current():
                with session.host.target() as (_, key, _):
                    return key == exact

            original = agent.offer_original(body, current=current,
                                             authorize=lambda recipient: recipient == binding)
            command = ingress.authorized_command("original", f"Grant access to original {original}")
            self.assertEqual(agent.command(command), {"result": "MarkerABC"})
            self.assertIn("Customer", json.dumps(agent.command(["snapshot"])))
            self.assertNotIn("MarkerABC", json.dumps(agent.command(["snapshot"])))
            self.assertIn("refused", agent.command(["history", original]))
            self.assertIn("refused", agent.command(["retained", original]))
            self.assert_preview_denies_grant(broker, original, command[-1])

            page.reload()
            self.assertIn("refused", agent.command(command))
            returned = []

            def incident(notice):
                returned.append(notice)
                return runtime.on_exposure(broker, notice)

            broker.notify = incident
            incident_id = broker.expose(session.host.identity.session)
            self.assertEqual(returned, [broker.incident(incident_id)])
            self.assertIn("refused", agent.command(command))
            self.assertEqual(agent.command(["snapshot"]), {"refused": True})
            self.assertEqual(self.store.audit()[-1]["outcome"], "contained")
            metadata = json.dumps({"audit": self.store.audit(), "notices": returned})
            self.assertNotIn("MarkerABC", metadata)
            self.assertNotIn(original, metadata)

        fresh = IncidentRuntime(Policy(True), isolated=lambda: True)
        with fixture(runtime=fresh) as (new_session, _, _):
            replacement = DelegatedSession(self.store, binding, new_session, task_deadline=150)
            self.assertIn("refused", replacement.command(command))
            self.assertIn("Customer", json.dumps(replacement.command(["snapshot"])))

    def assert_preview_denies_grant(self, broker, original, grant):
        from fastapi import FastAPI
        from fastapi.testclient import TestClient
        from handoff import mount
        from sanitizer.delivery import Broker
        from sanitizer.management import Management
        from test_dashboard_editor import OWNER, ORIGIN, editor_app, principal

        alternate = Broker(Path(self.directory) / "preview-unused", lambda: self.now)
        self.addCleanup(alternate.db.close)
        _, owner = editor_app(Management(broker, alternate, bytes(32)), OWNER)
        app = FastAPI()
        mount(app, owner, principal, lambda: self.fail("agent reached private preview capture"))
        with TestClient(app, base_url=ORIGIN) as client:
            response = client.get(
                "/sanitizer/compare", params={"original": original, "delegation_id": grant},
                headers={"sec-fetch-site": "same-origin", "x-fixture-human": "agent"},
            )
        self.assertEqual(response.status_code, 403)
        self.assertNotIn("MarkerABC", response.text)

    @unittest.skipUnless(os.environ.get("P319_CLI"), "set P319_CLI to the branch binary")
    def test_hosted_cli_cannot_carry_another_tasks_original_grant(self):
        binary = Path(os.environ["P319_CLI"]).absolute()
        task = HostedTask(self.store, self.binding, self.session, binary=binary, task_deadline=150)
        peer = HostedTask(
            self.store, Binding("human", "peer", "task-other", "session-other", "profile"),
            Session("profile", None, runtime=IncidentRuntime(isolated=lambda: True)),
            binary=binary, task_deadline=150,
        )
        workers = [Thread(target=host.serve) for host in (task, peer)]
        for worker in workers:
            worker.start()
        def join_tasks():
            for worker in workers:
                worker.join(5)
                self.assertFalse(worker.is_alive())

        self.addCleanup(join_tasks)
        self.addCleanup(peer.close, "cancelled")
        self.addCleanup(task.close, "completed")
        self.assertTrue(task.wait_ready(5))
        self.assertTrue(peer.wait_ready(5))

        with self.assertRaisesRegex(ValueError, "authenticated original owner"):
            task.offer_original("bad custody", authenticated_operator="peer",
                                current=lambda: True, authorize=lambda _: True)
        original = task.offer_original("cli-original", authenticated_operator="human",
                                       current=lambda: True, authorize=lambda _: True)

        def operator_turn(operator):
            producer, host = socket.socketpair()
            with producer, host:
                producer.settimeout(5)
                thread = Thread(target=task.serve_operator_turn, args=(host,),
                                kwargs={"authenticated_operator": operator})
                thread.start()
                try:
                    turn = ["grant", f"Grant access to original {original}"]
                    producer.sendall((json.dumps(turn) + "\n").encode())
                    with producer.makefile("rb") as stream:
                        return json.loads(stream.readline())
                finally:
                    thread.join(5)
                    self.assertFalse(thread.is_alive())

        def cli(admission, command):
            env = {"PATH": os.environ["PATH"], "HOME": self.directory}
            with admission.spawn_agent(command, env=env, stdout=subprocess.PIPE,
                                       stderr=subprocess.PIPE) as process:
                stdout, stderr = process.communicate(timeout=5)
                return process.returncode, stdout, stderr

        self.assertEqual(operator_turn("peer"), {"refused": True})
        command = operator_turn("human")["result"]
        ok, stdout, _ = cli(task, command)
        self.assertEqual(ok, 0)
        self.assertEqual(json.loads(stdout), {"result": "cli-original"})
        denied, stdout, stderr = cli(peer, command)
        self.assertEqual(denied, 1)
        self.assertNotIn(b"cli-original", stdout + stderr)
        self.assertFalse(task.revoke_original(command[-1], authenticated_operator="peer"))
        self.assertTrue(task.revoke_original(command[-1], authenticated_operator="human"))
        self.assertEqual(cli(task, command)[0], 1)
