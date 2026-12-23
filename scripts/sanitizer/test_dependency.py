"""Public lifecycle contract with two synthetic consumers and isolated releases."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from dependency import Consumer, Deployment, OwnerUnavailable, SharedDependency, SharedState


class CompatibleReuse(unittest.TestCase):
    def test_reuses_existing_deployment_without_staging_or_switching(self):
        class ExistingProvider:
            def snapshot(self):
                return SharedState(
                    generation=1,
                    active=Deployment("existing", 1),
                    previous=None,
                    consumers=(Consumer("scrapaper", frozenset({1})),),
                )

            def probe(self, deployment, consumer):
                return deployment.revision == "existing"

        dependency = SharedDependency(ExistingProvider(), Consumer("agent-browser", frozenset({1})))

        self.assertEqual(dependency.ensure("new").state, "reused")


class IsolatedOwner:
    """Stage fixture service executables and keep owner data in a separate path."""

    def __init__(self, root):
        self.root = root
        self.data = root / "consumer-data"
        self.data.write_text("synthetic owner data\n")
        self.releases = {
            "first": (1, ("agent-browser", "scrapaper", "remote-view")),
            "second": (1, ("agent-browser", "scrapaper")),
            "incompatible": (2, ("agent-browser", "scrapaper")),
            "broken": (1, ("agent-browser",)),
        }
        self.consumers = (Consumer("scrapaper", frozenset({1})),)
        self.selected = None
        self.previous = None
        self.generation = 0
        self.fail_only_after_activation = False
        self.admit_peer_when_probed = None

    def snapshot(self):
        return SharedState(self.generation, self.selected, self.previous, self.consumers)

    def stage(self, revision):
        protocol, accepting = self.releases[revision]
        executable = self.root / (revision + ".py")
        executable.write_text(
            "import sys\n"
            f"if sys.argv[1] in {accepting!r} and sys.argv[2] == 'synthetic-customer':\n"
            "    print('[customer]')\n"
            "else:\n"
            "    raise SystemExit(1)\n"
        )
        return Deployment(revision, protocol)

    def probe(self, deployment, consumer):
        if deployment.revision == self.admit_peer_when_probed:
            self.consumers += (Consumer("remote-view", frozenset({1})),)
            self.generation += 1
            self.admit_peer_when_probed = None
        if self.fail_only_after_activation and deployment == self.selected:
            return False
        executable = self.root / (deployment.revision + ".py")
        command = [sys.executable, "-I", str(executable), consumer.name, "synthetic-customer"]
        result = subprocess.run(command, capture_output=True, text=True, timeout=5, check=False)
        return result.returncode == 0 and result.stdout == "[customer]\n"

    def activate(self, expected, candidate):
        if self.snapshot() != expected:
            return False
        self.previous = self.selected
        self.selected = candidate
        self.generation += 1
        return True


class IsolatedInstall(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.owner = IsolatedOwner(Path(directory.name))
        self.browser = Consumer("agent-browser", frozenset({1}))
        self.dependency = SharedDependency(self.owner, self.browser)

    def assert_consumers_work(self, revision):
        active = self.owner.snapshot().active
        self.assertEqual(active.revision, revision)
        self.assertTrue(self.owner.probe(active, self.browser))
        self.assertTrue(self.owner.probe(active, self.owner.consumers[0]))
        self.assertEqual(self.owner.data.read_text(), "synthetic owner data\n")

    def test_missing_service_installs_requested_revision_for_both_consumers(self):
        self.assertEqual(self.dependency.doctor().state, "missing")
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        self.assertEqual(self.dependency.doctor().state, "compatible")
        self.assert_consumers_work("first")

    def test_coordinated_upgrade_and_rollback_preserve_both_consumers(self):
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        self.assertEqual(self.dependency.upgrade("first", "second").state, "upgraded")
        self.assert_consumers_work("second")
        self.assertEqual(self.dependency.rollback("second", "first").state, "rolled-back")
        self.assert_consumers_work("first")


    def test_diagnoses_incompatible_existing_service_without_replacement(self):
        self.owner.consumers = (Consumer("scrapaper", frozenset({1, 2})),)
        incompatible = self.owner.stage("incompatible")
        self.assertTrue(self.owner.activate(self.owner.snapshot(), incompatible))
        original = self.owner.snapshot()

        result = self.dependency.ensure("first")

        self.assertEqual(result.state, "incompatible")
        self.assertEqual(self.owner.snapshot(), original)
        self.assertTrue(self.owner.probe(incompatible, self.owner.consumers[0]))
        self.assertFalse((self.owner.root / "first.py").exists())

    def test_does_not_switch_when_an_existing_consumer_fails_candidate_probe(self):
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        original = self.owner.snapshot()

        self.assertEqual(self.dependency.upgrade("first", "broken").state, "unverified")

        self.assertEqual(self.owner.snapshot(), original)
        self.assert_consumers_work("first")

    def test_upgraded_receipt_requires_post_activation_delivery(self):
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        self.owner.fail_only_after_activation = True

        result = self.dependency.upgrade("first", "second")

        self.assertEqual(result.state, "active-unverified")
        self.assertEqual(self.owner.snapshot().active.revision, "second")
        self.assertEqual(self.owner.snapshot().previous.revision, "first")

    def test_consumer_admitted_during_probes_fences_activation(self):
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        self.owner.admit_peer_when_probed = "second"

        result = self.dependency.upgrade("first", "second")

        self.assertEqual(result.state, "changed")
        self.assert_consumers_work("first")
        self.assertTrue(self.owner.probe(self.owner.selected, self.owner.consumers[-1]))

    def test_doctor_does_not_confirm_a_stale_consumer_roster(self):
        self.assertEqual(self.dependency.ensure("first").state, "installed")
        self.owner.admit_peer_when_probed = "first"

        self.assertEqual(self.dependency.doctor().state, "changed")
        self.assertEqual(self.dependency.doctor().state, "compatible")

    def test_unreachable_owner_is_distinct_from_confirmed_absence(self):
        class UnreachableOwner:
            def snapshot(self):
                raise OwnerUnavailable("synthetic private adapter detail")

        dependency = SharedDependency(UnreachableOwner(), self.browser)

        result = dependency.ensure("first")

        self.assertEqual(result.state, "unavailable")
        self.assertNotIn("synthetic private adapter detail", result.guidance)


if __name__ == "__main__":
    unittest.main()
