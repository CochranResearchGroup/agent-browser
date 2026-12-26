"""Exercise persistent policy through owner control and supervised commands."""
from pathlib import Path
import tempfile
import unittest

from gateway import Runtime, Session
from operator_status import OperatorSettings
from settings import SettingsStore


class SettingsTests(unittest.TestCase):
    def test_master_precedence_and_offline_recovery_survive_reopen(self):
        with tempfile.TemporaryDirectory() as directory:
            database = Path(directory) / "settings.sqlite"
            store = SettingsStore(database, "human")
            operator = OperatorSettings(store, profiles=("first", "second"))
            session = Session("first", lambda argv: "same signed-in page",
                              runtime=Runtime(isolated=lambda: True, settings=store))

            def read():
                return operator.command(dict(owner="human", action="settings"))["result"]

            def save(setting, value, profile=None):
                fields = dict(owner="human", action="settings", setting=setting, value=value,
                              revision=read()["revision"])
                if profile is not None:
                    fields["profile"] = profile
                return operator.command(fields)["result"]

            self.assertFalse(read()["globalEnabled"])
            self.assertEqual(session.command(["eval", "document.title"]),
                             {"result": "same signed-in page"})
            self.assertEqual(save("profile", "enabled", "first")["profiles"]["first"],
                             {"configured": "enabled", "effectiveEnabled": True})
            self.assertEqual(session.command(["eval", "document.title"]), {"refused": True})
            self.assertEqual(save("master", "off")["profiles"]["first"],
                             {"configured": "enabled", "effectiveEnabled": False})
            self.assertEqual(session.command(["eval", "document.title"]),
                             {"result": "same signed-in page"})
            store = SettingsStore(database, "human")
            operator = OperatorSettings(store, profiles=("first", "second"))
            self.assertFalse(read()["masterEnabled"])
            self.assertEqual(save("master", "on")["profiles"]["first"],
                             {"configured": "enabled", "effectiveEnabled": True})
            self.assertEqual(session.command(["eval", "document.title"]), {"refused": True})
            save("global", "on")
            self.assertEqual(save("profile", "disabled", "first")["profiles"]["first"],
                             {"configured": "disabled", "effectiveEnabled": False})
            self.assertEqual(save("profile", "inherit", "first")["profiles"]["first"],
                             {"configured": "inherit", "effectiveEnabled": True})

    def test_delegation_is_bound_to_owner_profile_action_and_deadline(self):
        from delegation import Binding, CodexIngress, DelegatedSession, DelegationStore

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            store = SettingsStore(root / "settings.sqlite", "human")
            control = OperatorSettings(store, profiles=("first", "second"))
            time = (100, 101)
            grants = DelegationStore(root / "grants.sqlite", clock=lambda: time)
            binding = Binding("human", "agent", "task", "session", "first")
            session = Session("first", None, runtime=Runtime(isolated=lambda: True, settings=store))
            ingress = CodexIngress(grants, binding, task_deadline=200, settings=store)
            agent = DelegatedSession(grants, binding, session, settings=control)

            def read():
                return control.command({"owner": "human", "action": "settings"})["result"]

            grant = ingress.operator_prompt("turn-1", "Set Sanitizer for my profile to Always enabled.")
            self.assertIsNotNone(grant)
            command = ["sanitizer", "settings", "profile", "first", "enabled", "--delegation-id", grant]
            self.assertEqual(agent.command(command[:-2]), {"refused": "delegation_request_invalid"})
            self.assertEqual(agent.command(command[:3] + ["second"] + command[4:]),
                             {"refused": "delegation_outside_scope"})
            self.assertEqual(agent.command(command[:4] + ["disabled"] + command[5:]),
                             {"refused": "delegation_outside_scope"})
            self.assertEqual(agent.command(command)["result"]["authority"], "delegated")
            self.assertEqual(read()["profiles"]["first"]["configured"], "enabled")
            self.assertEqual(agent.command(command), {"refused": "delegation_replayed"})
            grant = ingress.operator_prompt("turn-2", "Turn off the Sanitizer master switch.")
            self.assertIsNotNone(grant)
            time = (199, 200)
            self.assertEqual(agent.command(["sanitizer", "settings", "master", "off",
                                            "--delegation-id", grant]),
                             {"refused": "delegation_expired"})
            self.assertTrue(read()["masterEnabled"])

    def test_owner_change_withholds_pending_reply_and_fences_live_references(self):
        from test_protected import fixture

        with tempfile.TemporaryDirectory() as directory:
            store = SettingsStore(Path(directory) / "settings.sqlite", "demo")
            control = OperatorSettings(store, profiles=("demo",))
            base = dict(owner="demo", action="settings")

            def save(setting, value, *, profile=None):
                revision = control.command(base)["result"]["revision"]
                fields = dict(base, setting=setting, value=value, revision=revision)
                if profile is not None:
                    fields["profile"] = profile
                return control.command(fields)

            save("profile", "enabled", profile="demo")
            runtime = Runtime(isolated=lambda: True, settings=store)
            with fixture(runtime=runtime) as (admitted, page, _):
                page.context.add_cookies([{
                    "name": "synthetic-session", "value": "signed-in", "url": "https://example.invalid",
                }])
                session = Session("demo", lambda argv: page.evaluate(argv[1]),
                                  runtime=runtime, host=admitted.host)

                def ref(result):
                    return next(row["ref"] for row in result if row["role"] == "button")

                initial = ref(session.command(["snapshot"])["result"])
                dispatch = session.host.dispatch

                def interleaved(argv):
                    result = dispatch(argv)
                    save("master", "off")
                    save("master", "on")
                    return result

                session.host.dispatch = interleaved
                self.assertEqual(session.command(["snapshot"]), {"refused": True})
                session.host.dispatch = dispatch
                self.assertEqual(session.command(["click", initial]), {"refused": True})
                self.assertIsNone(page.evaluate("window.calls"))
                new = ref(session.command(["snapshot"])["result"])
                self.assertNotEqual(new, initial)
                self.assertIn("result", session.command(["click", new]))
                self.assertEqual(page.evaluate("window.calls"), 1)
                save("master", "off")
                raw = session.command(["eval", "[document.title, document.cookie, window.calls]"])
                self.assertEqual(raw, {"result": ["Demo", "synthetic-session=signed-in", 1]})

    def test_reopens_preferences_without_sanitizer_dependencies(self):
        import subprocess
        import sys

        with tempfile.TemporaryDirectory() as directory:
            database = Path(directory) / "settings.sqlite"
            store = SettingsStore(database, "human")
            control = OperatorSettings(store, profiles=("profile",))
            control.command(dict(owner="human", action="settings", setting="profile", profile="profile",
                                 value="enabled", revision=0))
            subprocess.run(
                [sys.executable, "-I", "-S", "-c", """
import sys
sys.path.insert(0, sys.argv[1])
from settings import SettingsStore
from operator_status import OperatorSettings
control = OperatorSettings(SettingsStore(sys.argv[2], 'human'), profiles=('profile',))
result = control.command(dict(owner='human', action='settings', setting='master',
                              value='off', revision=1))['result']
assert result['profiles']['profile'] == {'configured': 'enabled', 'effectiveEnabled': False}
""", str(Path(__file__).resolve().parent), str(database)], check=True, timeout=5,
            )
            with store.snapshot() as settings:
                self.assertFalse(settings.master)
                self.assertFalse(settings.enabled("profile"))

    def test_store_rejects_wrong_owner_profile_and_stale_revision(self):
        with tempfile.TemporaryDirectory() as directory:
            database = Path(directory) / "settings.sqlite"
            store = SettingsStore(database, "human")
            control = OperatorSettings(store, profiles=("authorized",))
            arguments = dict(owner="human", action="settings", setting="master", value="off", revision=0)
            self.assertEqual(control.command(arguments | {"owner": "agent"}), {"refused": True})
            self.assertEqual(control.command(arguments | {"setting": "profile", "value": "enabled",
                                                          "profile": "unknown"}), {"refused": True})
            self.assertFalse(control.command(arguments)["result"]["masterEnabled"])
            self.assertEqual(control.command(arguments | {"value": "on"}), {"refused": "settings_changed"})
            with self.assertRaisesRegex(ValueError, "settings owner mismatch"):
                SettingsStore(database, "agent")
