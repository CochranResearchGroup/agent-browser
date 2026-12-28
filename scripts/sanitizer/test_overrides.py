"""Trusted instruction, operator control and browser delivery seams for temporary overrides."""
from pathlib import Path
import tempfile
import unittest

from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore
from gateway import Runtime, Session
from operator_status import OperatorSettings
from settings import SettingsChange, SettingsStore


class OverrideTests(unittest.TestCase):
    def test_task_override_requires_trusted_turn_and_restores_current_preferences(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            store = SettingsStore(root / "settings", "owner", clock=lambda: (100, 101))
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            grants = DelegationStore(root / "grants", clock=lambda: (100, 101))
            binding = Binding("owner", "agent", "task", "session", "profile")
            session = Session("profile", lambda _: "ordinary", runtime=Runtime(
                isolated=lambda: True, settings=store))
            agent = DelegatedSession(grants, binding, session, settings=controls)
            ingress = CodexIngress(grants, binding, task_deadline=200, settings=store)
            command = ingress.authorized_command("turn", "Temporarily disable Sanitizer")
            self.assertIsNotNone(command)
            self.assertEqual(agent.command([*command[:-1], "0" * 32]),
                             {"refused": "delegation_missing"})
            self.assertEqual(agent.command(["eval", "example"]), {"refused": True})
            self.assertIn("result", agent.command(command))
            self.assertEqual(agent.command(["eval", "example"]), {"result": "ordinary"})
            self.assertEqual(agent.command(command), {"refused": "delegation_replayed"})
            controls.apply(SettingsChange("profile", "enabled", "profile"), source="cli")
            pending = ingress.authorized_command("pending", "Temporarily disable Sanitizer")
            agent.task_finished("completed")
            self.assertEqual(agent.command(["eval", "example"]), {"refused": True})
            self.assertEqual(controls.read()["result"]["profiles"]["profile"],
                             {"configured": "enabled", "effectiveEnabled": True})
            self.assertEqual(store.override_audit()[0]["outcome"], "completed")
            reopened = DelegatedSession(grants, binding, Session(
                "profile", None, runtime=Runtime(isolated=lambda: True, settings=store)),
                settings=controls)
            self.assertEqual(reopened.command(pending), {"refused": "delegation_override_unavailable"})

    def test_owner_revocation_is_revision_checked_and_fences_pending_delivery(self):
        from threading import Event, Thread

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            time = lambda: (100, 101)
            store = SettingsStore(root / "settings", "owner", clock=time)
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            grants = DelegationStore(root / "grants", clock=time)
            binding = Binding("owner", "agent", "task", "session", "profile")
            started, release = Event(), Event()

            def ordinary(_):
                started.set()
                if not release.wait(5):
                    raise TimeoutError
                return "pending original"

            agent = DelegatedSession(grants, binding, Session(
                "profile", ordinary, runtime=Runtime(isolated=lambda: True, settings=store)),
                settings=controls)
            command = CodexIngress(grants, binding, task_deadline=200, settings=store).authorized_command(
                "turn", "Temporarily disable Sanitizer")
            override = agent.command(command)["result"]["overrideId"]
            request = {"owner": "owner", "action": "settings", "setting": "revoke-override",
                       "value": override, "revision": controls.read()["result"]["revision"]}
            self.assertEqual(controls.command(request | {"owner": "agent"}), {"refused": True})
            self.assertEqual(controls.command(request | {"revision": 0}),
                             {"refused": "settings_changed"})
            self.assertEqual(agent.command(["sanitizer", "overrides", "revoke", override, "--operator"]),
                             {"refused": "delegation_request_invalid"})
            replies = []
            pending = Thread(target=lambda: replies.append(agent.command(["eval", "example"])))
            pending.start()
            try:
                self.assertTrue(started.wait(5))
                revoked = controls.command(request)["result"]
                self.assertEqual(revoked["temporaryOverrides"], [])
            finally:
                release.set()
                pending.join(5)
            self.assertEqual(replies, [{"refused": True}])
            self.assertEqual(agent.command(["eval", "example"]), {"refused": True})
            record = store.override_audit()[0]
            self.assertEqual(record["outcome"], "revoked")
            self.assertEqual(record["restored_revision"], revoked["revision"])
            self.assertNotIn("pending original", str(record))

    def test_explicit_scope_matches_only_the_authorized_agent_and_target(self):
        read = ["eval", "example"]
        identities = (
            Binding("owner", "agent", "issuing-task", "issuing-session", "profile"),
            Binding("owner", "agent", "same-session", "issuing-session", "profile"),
            Binding("owner", "agent", "same-profile", "other-session", "profile"),
            Binding("owner", "agent", "different-profile", "other-session", "different"),
            Binding("owner", "peer", "peers-task", "issuing-session", "profile"),
        )
        commands = {
            "for this session": (0, 1),
            "for my profile": (0, 1, 2),
            "globally for this agent": (0, 1, 2, 3),
        }
        for phrase, affected in commands.items():
            with self.subTest(phrase=phrase), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                clock = lambda: (100, 101)
                store = SettingsStore(root / "settings", "owner", clock=clock)
                controls = OperatorSettings(store, profiles=("profile", "different"))
                controls.apply(SettingsChange("global", "on"), source="cli")
                grants = DelegationStore(root / "grants", clock=clock)

                def open_agent(binding, runtime=None, *, host=None):
                    return DelegatedSession(grants, binding, Session(
                        binding.profile, lambda _: "ordinary",
                        runtime=runtime or Runtime(isolated=lambda: True, settings=store), host=host,
                    ), settings=controls)

                agents = [open_agent(binding) for binding in identities]
                runtime = Runtime(isolated=lambda: True, settings=store)
                shared_issuer = open_agent(identities[0], runtime)
                shared_peer = open_agent(identities[-1], runtime, host=FixtureProtectedHost())
                ingress = CodexIngress(grants, identities[0], task_deadline=200, settings=store)
                command = ingress.authorized_command("turn", f"Temporarily disable Sanitizer {phrase}")
                broadened = [*command[:3], "task", *command[4:]]
                self.assertEqual(agents[0].command(broadened), {"refused": "delegation_outside_scope"})
                self.assertEqual(agents[-1].command(command), {"refused": "delegation_missing"})
                self.assertIn("result", agents[0].command(command))
                self.assertEqual(grants.audit()[0]["scope"], command[3])
                for index, agent in enumerate(agents):
                    self.assertEqual(agent.command(read), {"result": "ordinary"} if index in affected
                                     else {"refused": True})
                self.assertEqual(shared_issuer.command(read),
                                 {"refused": "temporary_override_isolation_required"})
                self.assertEqual(shared_peer.command(["snapshot"]), {"result": "protected"})
                agents[0].task_finished("cancelled")
                self.assertEqual(controls.read()["result"]["temporaryOverrides"], [])
                self.assertEqual(store.override_audit()[0]["outcome"], "cancelled")
                self.assertEqual(shared_peer.command(["snapshot"]), {"result": "protected"})
                self.assertEqual(agents[1].command(read), {"refused": True})

    def _supersession_host(self, directory):
        root, clock = Path(directory), lambda: (100, 101)
        store = SettingsStore(root / "settings", "owner", clock=clock)
        controls = OperatorSettings(store, profiles=("profile",))
        controls.apply(SettingsChange("global", "on"), source="cli")
        grants = DelegationStore(root / "grants", clock=clock)

        def admit(agent, task):
            binding = Binding("owner", agent, task, "session-" + agent, "profile")
            return (CodexIngress(grants, binding, task_deadline=200, settings=store),
                    DelegatedSession(grants, binding, Session(
                        "profile", lambda _: "ordinary",
                        runtime=Runtime(isolated=lambda: True, settings=store)), settings=controls))

        return controls, grants, admit

    def test_newer_dashboard_or_cli_decision_supersedes_an_unredeemed_instruction(self):
        for source in ("dashboard", "cli"):
            for prompt in ("Turn off the Sanitizer master switch", "Temporarily disable Sanitizer"):
                with self.subTest(source=source, prompt=prompt), tempfile.TemporaryDirectory() as directory:
                    controls, grants, admit = self._supersession_host(directory)
                    ingress, agent = admit("agent", "task")
                    stale = ingress.authorized_command("turn", prompt)
                    controls.apply(SettingsChange("master", "on"), source=source)
                    self.assertEqual(agent.command(stale), {"refused": "delegation_superseded"})
                    self.assertTrue(controls.read()["result"]["masterEnabled"])
                    self.assertEqual(agent.command(["eval", "example"]), {"refused": True})
                    self.assertEqual(agent.command(stale), {"refused": "delegation_replayed"})
                    renewed = ingress.authorized_command("later-turn", prompt)
                    self.assertIn("result", agent.command(renewed))

    def test_revocation_supersedes_other_unredeemed_overrides(self):
        with tempfile.TemporaryDirectory() as directory:
            controls, grants, admit = self._supersession_host(directory)
            ingress, agent = admit("agent", "task")
            active = ingress.authorized_command("turn-1", "Temporarily disable Sanitizer")
            override = agent.command(active)["result"]["overrideId"]
            pending = ingress.authorized_command("turn-2", "Temporarily disable Sanitizer")
            controls.revoke_override(override)
            self.assertEqual(agent.command(pending), {"refused": "delegation_superseded"})
            self.assertEqual(agent.command(["eval", "example"]), {"refused": True})

    def test_newer_instruction_wins_whatever_order_the_agent_redeems(self):
        for older, newer in (
            ("Disable Sanitizer", "Enable Sanitizer"),
            ("Turn off the Sanitizer master switch", "Enable Sanitizer"),
            ("Turn off the Sanitizer master switch", "Turn on the Sanitizer master switch"),
        ):
            with self.subTest(older=older, newer=newer), tempfile.TemporaryDirectory() as directory:
                controls, grants, admit = self._supersession_host(directory)
                ingress, agent = admit("agent", "task")
                stale = ingress.authorized_command("turn-1", older)
                current = ingress.authorized_command("turn-2", newer)
                self.assertIn("result", agent.command(current))
                self.assertEqual(agent.command(stale), {"refused": "delegation_superseded"})
                self.assertTrue(controls.read()["result"]["masterEnabled"])
                self.assertEqual(agent.command(["eval", "example"]), {"refused": True})
                self.assertIn("superseded", [row["outcome"] for row in grants.audit()])

    def test_persistent_instruction_to_a_peer_supersedes_but_peer_overrides_stay_independent(self):
        with tempfile.TemporaryDirectory() as directory:
            controls, grants, admit = self._supersession_host(directory)
            first_ingress, first = admit("agent", "task")
            peer_ingress, peer = admit("peer", "peer-task")
            stale = first_ingress.authorized_command("turn-1", "Turn off the Sanitizer master switch")
            peer_ingress.authorized_command("turn-2", "Turn on the Sanitizer master switch")
            self.assertEqual(first.command(stale), {"refused": "delegation_superseded"})
            one = first_ingress.authorized_command("turn-3", "Temporarily disable Sanitizer")
            two = peer_ingress.authorized_command("turn-4", "Temporarily disable Sanitizer")
            self.assertIn("result", first.command(one))
            self.assertIn("result", peer.command(two))

    def test_a_question_is_not_an_instruction_to_change_protection(self):
        with tempfile.TemporaryDirectory() as directory:
            controls, grants, admit = self._supersession_host(directory)
            ingress, agent = admit("agent", "task")
            for index, prompt in enumerate((
                "Disable Sanitizer?", "Turn off the Sanitizer master switch?",
                "Temporarily disable Sanitizer globally?!",
            )):
                self.assertIsNone(ingress.authorized_command(f"turn-{index}", prompt))
            self.assertEqual(grants.audit(), [])

    def test_a_host_without_the_settings_store_cannot_issue_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            grants = DelegationStore(Path(directory) / "grants", clock=lambda: (100, 101))
            ingress = CodexIngress(grants, Binding("owner", "agent", "task", "session", "profile"),
                                   task_deadline=200)
            self.assertIsNone(ingress.authorized_command("turn", "Disable Sanitizer"))
            self.assertIsNotNone(ingress.authorized_command("status", "Show Sanitizer status"))

    def test_new_protected_peer_fences_an_inflight_ordinary_result(self):
        from threading import Event, Thread

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            clock = lambda: (100, 101)
            store = SettingsStore(root / "settings", "owner", clock=clock)
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            grants = DelegationStore(root / "grants", clock=clock)
            binding = Binding("owner", "agent", "task", "session", "profile")
            runtime = Runtime(isolated=lambda: True, settings=store)
            started, release = Event(), Event()

            def ordinary(_):
                started.set()
                if not release.wait(5):
                    raise TimeoutError
                return "pending original"

            agent = DelegatedSession(grants, binding, Session("profile", ordinary, runtime=runtime),
                                     settings=controls)
            override = CodexIngress(grants, binding, task_deadline=200, settings=store).authorized_command(
                "turn", "Temporarily disable Sanitizer")
            self.assertIn("result", agent.command(override))
            replies = []
            pending = Thread(target=lambda: replies.append(agent.command(["eval", "example"])))
            pending.start()
            try:
                self.assertTrue(started.wait(5))
                peer = Session("profile", None, runtime=runtime, host=FixtureProtectedHost())
            finally:
                release.set()
                pending.join(5)
            self.assertEqual(replies, [{"refused": True}])
            self.assertEqual(peer.command(["snapshot"]), {"result": "protected"})

    def test_standing_override_is_enrolled_by_operator_and_ends_at_earliest_deadline(self):
        from delegation import StandingOverride
        from overrides import OverrideChange

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            now = (100, 101)

            def clock():
                return now

            store = SettingsStore(root / "settings", "owner", clock=clock)
            controls = OperatorSettings(store, profiles=("profile",))
            grants = DelegationStore(root / "grants", clock=clock)
            rule = StandingOverride("owner", "agent", "profile", 150, OverrideChange(True))
            binding = Binding("owner", "agent", "task", "session", "profile")
            denied = CodexIngress(grants, Binding("owner", "peer", "task", "session", "profile"),
                                  task_deadline=200, settings=store, standing_override=rule)
            self.assertIsNone(denied.task_started_override("start"))
            host = CodexIngress(grants, binding, task_deadline=200, settings=store, standing_override=rule)
            agent = DelegatedSession(grants, binding, Session(
                "profile", lambda _: "ordinary", host=FixtureProtectedHost(),
                runtime=Runtime(isolated=lambda: True, settings=store)), settings=controls)
            command = host.task_started_override("start")
            self.assertIn("result", agent.command(command))
            self.assertIsNone(host.task_started_override("start"))
            self.assertEqual(agent.command(["snapshot"]), {"result": "protected"})
            self.assertEqual(controls.read()["result"]["temporaryOverrides"][0]["expiresAt"], 150)
            now = (149, 150)
            self.assertEqual(agent.command(["eval", "example"]), {"result": "ordinary"})
            self.assertEqual(grants.audit()[0]["source"], "standing")

    def test_interrupted_host_reconciles_expiry_with_qualified_time(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            now = (100, 101)

            def clock():
                return now

            binding = Binding("owner", "agent", "task", "session", "profile")

            def open_agent():
                store = SettingsStore(root / "settings", "owner", clock=clock)
                controls = OperatorSettings(store, profiles=("profile",))
                grants = DelegationStore(root / "grants", clock=clock)
                session = Session("profile", lambda _: "ordinary",
                                  runtime=Runtime(isolated=lambda: True, settings=store),
                                  host=FixtureProtectedHost())
                return controls, grants, DelegatedSession(grants, binding, session, settings=controls)

            controls, grants, agent = open_agent()
            ingress = CodexIngress(grants, binding, task_deadline=200, settings=controls.store)
            command = ingress.authorized_command("turn", "Temporarily enable Sanitizer for this task")
            self.assertIn("result", agent.command(command))
            self.assertEqual(agent.command(["snapshot"]), {"result": "protected"})
            controls.apply(SettingsChange("master", "off"), source="cli")
            self.assertEqual(agent.command(["eval", "example"]), {"result": "ordinary"})
            controls.apply(SettingsChange("master", "on"), source="cli")
            controls, _, reopened = open_agent()
            self.assertEqual(reopened.command(["snapshot"]), {"result": "protected"})
            now = None
            self.assertFalse(controls.read()["result"]["temporaryOverridesClockQualified"])
            self.assertEqual(reopened.command(["eval", "example"]),
                             {"refused": "delegation_clock_unavailable"})
            now = 199, 200
            self.assertEqual(reopened.command(["eval", "example"]), {"result": "ordinary"})
            self.assertEqual(controls.read()["result"]["temporaryOverrides"], [])
            self.assertEqual(controls.store.override_audit()[0]["outcome"], "expired")
            self.assertEqual(reopened.command(command), {"refused": "delegation_replayed"})


    def test_global_suspension_restores_after_reopen_uncertainty_and_newer_decisions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            now = (100, 101)

            def clock():
                return now

            def reopen():
                store = SettingsStore(root / "settings", "owner", clock=clock)
                controls = OperatorSettings(store, profiles=("profile",))
                grants = DelegationStore(root / "grants", clock=clock)
                return store, controls, grants

            def session(store, profile):
                return Session(profile, lambda _: "ordinary", host=FixtureProtectedHost(),
                               runtime=Runtime(isolated=lambda: True, settings=store))

            store, controls, grants = reopen()
            controls.apply(SettingsChange("global", "on"), source="cli")
            binding = Binding("owner", "agent", "task", "session", "profile")
            agent = DelegatedSession(grants, binding, session(store, "profile"), settings=controls)
            unrelated = Session("profile", lambda _: "independent runtime")
            peer = session(store, "profile")
            scheduled_job = session(store, "job-profile")
            ingress = CodexIngress(grants, binding, task_deadline=120, settings=store)
            self.assertEqual(peer.command(["snapshot"]), {"result": "protected"})
            command = ingress.authorized_command("suspend", "Disable Sanitizer globally for 1 minute")
            self.assertIsNotNone(command)
            broadened = [*command[:4], "161", *command[5:]]
            self.assertEqual(agent.command(broadened), {"refused": "delegation_outside_scope"})
            self.assertIn("result", agent.command(command))
            self.assertEqual(peer.command(["snapshot"]), {"result": "ordinary"})
            self.assertEqual(scheduled_job.command(["snapshot"]), {"result": "ordinary"})
            self.assertEqual(unrelated.command(["snapshot"]), {"result": "independent runtime"})
            suspension = controls.read()["result"]["globalSuspension"]
            self.assertEqual(suspension["expiresAt"], 160)
            self.assertEqual(suspension["remainingSeconds"], 59)
            pending = ingress.authorized_command("pending", "Disable Sanitizer globally for 2 minutes")
            agent.task_finished("completed")
            resumed = DelegatedSession(grants, binding, session(store, "profile"), settings=controls)
            self.assertEqual(resumed.command(pending), {"refused": "delegation_task_ended"})
            self.assertEqual(controls.read()["result"]["globalSuspension"]["id"], suspension["id"])

            now = (140, 141)
            store, controls, _ = reopen()
            self.assertEqual(controls.read()["result"]["globalSuspension"]["expiresAt"], 160)
            restarted = session(store, "profile")
            self.assertEqual(restarted.command(["snapshot"]), {"result": "ordinary"})
            now = None
            self.assertEqual(restarted.command(["snapshot"]), {"result": "protected"})
            restored = controls.read()["result"]
            self.assertIsNone(restored["globalSuspension"])
            self.assertEqual(restored["activity"][-1]["outcome"], "clock-unavailable")

            now = (145, 146)
            one = controls.suspend_global(15, source="cli")["result"]["globalSuspension"]
            two = controls.suspend_global(25, source="cli")["result"]["globalSuspension"]
            self.assertNotEqual(one["id"], two["id"])
            now = (160, 161)
            self.assertEqual(controls.read()["result"]["globalSuspension"]["id"], two["id"])
            controls.apply(SettingsChange("master", "on"), source="cli")
            self.assertEqual(restarted.command(["snapshot"]), {"result": "protected"})
            now = (175, 176)
            result = controls.read()["result"]
            self.assertIsNone(result["globalSuspension"])
            self.assertEqual([row["outcome"] for row in result["activity"]
                              if row["action"] == "suspend-global"],
                             ["clock-unavailable", "superseded", "re-enabled"])



    def test_explicit_global_disable_with_and_without_temporary_scope(self):
        with tempfile.TemporaryDirectory() as directory:
            controls, _, admit = self._supersession_host(directory)
            ingress, agent = admit("agent", "task")
            _, peer = admit("peer", "peer-task")
            command = ingress.authorized_command("temporary", "Temporarily disable Sanitizer globally")
            self.assertIn("result", agent.command(command))
            self.assertEqual(peer.command(["snapshot"]), {"result": "ordinary"})
            self.assertEqual(controls.read()["result"]["globalSuspension"]["expiresAt"], 200)
            command = ingress.authorized_command("enable", "Turn on Sanitizer globally")
            self.assertIn("result", agent.command(command))
            self.assertEqual(peer.command(["snapshot"]), {"refused": True})
            self.assertIsNone(controls.read()["result"]["globalSuspension"])
            command = ingress.authorized_command("durable", "Disable Sanitizer globally")
            self.assertIn("result", agent.command(command))
            self.assertEqual(peer.command(["snapshot"]), {"result": "ordinary"})
            settings = controls.read()["result"]
            self.assertFalse(settings["masterEnabled"])
            self.assertIsNone(settings["globalSuspension"])

    def test_global_deadline_fences_an_inflight_ordinary_observation(self):
        from threading import Event, Thread

        with tempfile.TemporaryDirectory() as directory:
            now = (100, 101)
            store = SettingsStore(Path(directory) / "settings", "owner", clock=lambda: now)
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            controls.suspend_global(60, source="cli")
            started, release = Event(), Event()

            def ordinary(_):
                started.set()
                if not release.wait(5):
                    raise TimeoutError
                return "synthetic original"

            agent = Session("profile", ordinary, host=FixtureProtectedHost(),
                            runtime=Runtime(isolated=lambda: True, settings=store))
            replies = []
            thread = Thread(target=lambda: replies.append(agent.command(["snapshot"])))
            thread.start()
            try:
                self.assertTrue(started.wait(5))
                now = (159, 160)
            finally:
                release.set()
                thread.join(5)
            self.assertFalse(thread.is_alive())
            self.assertEqual(replies, [{"refused": True}])
            self.assertEqual(agent.command(["snapshot"]), {"result": "protected"})
            self.assertEqual(controls.read()["result"]["activity"][-1]["outcome"], "expired")

    def test_only_trusted_same_task_descendants_inherit_and_revocation_fences_them(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            clock = lambda: (100, 101)
            store = SettingsStore(root / "settings", "owner", clock=clock)
            controls = OperatorSettings(store, profiles=("profile",))
            controls.apply(SettingsChange("global", "on"), source="cli")
            grants = DelegationStore(root / "grants", clock=clock)

            def admit(agent, task, *, parent=None):
                binding = Binding("owner", agent, task, "session-" + agent, "profile")
                session = Session("profile", lambda _: "ordinary", host=FixtureProtectedHost(),
                                  runtime=Runtime(isolated=lambda: True, settings=store))
                return binding, DelegatedSession(grants, binding, session, settings=controls,
                                                 parent=parent)

            binding, owner = admit("owner-agent", "task")
            _, child = admit("child", "task", parent=owner)
            _, grandchild = admit("grandchild", "task", parent=child)
            _, peer = admit("peer", "task")
            _, sibling = admit("sibling", "task", parent=owner)
            with self.assertRaises(ValueError):
                admit("other-task", "different", parent=owner)
            ingress = CodexIngress(grants, binding, task_deadline=200, settings=store)
            command = ingress.authorized_command("turn", "Temporarily disable Sanitizer")
            self.assertEqual(child.command(command), {"refused": "delegation_missing"})
            override_id = owner.command(command)["result"]["overrideId"]
            for member in (child, grandchild, sibling):
                self.assertEqual(member.command(["snapshot"]), {"result": "ordinary"})
            self.assertEqual(peer.command(["snapshot"]), {"result": "protected"})
            child.task_finished("completed")
            self.assertEqual(grandchild.command(["snapshot"]), {"result": "protected"})
            self.assertEqual(owner.command(["snapshot"]), {"result": "ordinary"})
            controls.revoke_override(override_id)
            self.assertEqual(owner.command(["snapshot"]), {"result": "protected"})
            self.assertEqual(sibling.command(["snapshot"]), {"result": "protected"})


class FixtureProtectedHost:
    def connected(self):
        return True

    def dispatch(self, argv):
        return "protected" if argv == ["snapshot"] else None
