"""Public lifecycle contract with two synthetic consumers and isolated releases."""

import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

from dependency import (
    Consumer,
    Deployment,
    OwnerUnavailable,
    SharedDependency,
    SharedState,
)

PINNED_PRIOR = "d517968f75b3a739593376fdf029b151f11dc24d"
PINNED_CURRENT = "944f46e869be5e654fff7e6c94ef633dce1a6e8b"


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


def sanitizer_source():
    if configured := os.environ.get("P318_SANITIZER_SOURCE"):
        return Path(configured)
    common = subprocess.run(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"],
        cwd=Path(__file__).resolve().parents[2],
        capture_output=True, text=True, check=True, timeout=10,
    ).stdout.strip()
    return Path(common).parents[1] / "sanitizer"


class PinnedOwner(IsolatedOwner):
    """Fixture coordinator for actual archived packages and durable synthetic rules."""

    def __init__(self, root):
        root.mkdir()
        super().__init__(root)
        self.store = root / "owner"
        self.active_deliveries = []

    def revision_dir(self, revision):
        return self.root / revision

    def stage(self, revision):
        if revision not in {PINNED_PRIOR, PINNED_CURRENT}:
            raise OwnerUnavailable("unknown fixture revision")
        destination = self.revision_dir(revision)
        archive = subprocess.run(
            ["git", "-C", str(sanitizer_source()), "archive", "--format=tar", revision,
             "src", "client/src"],
            capture_output=True, check=True, timeout=20,
        ).stdout
        destination.mkdir()
        with tarfile.open(fileobj=io.BytesIO(archive)) as source:
            source.extractall(destination, filter="data")
        return Deployment(revision, 1)

    def probe(self, deployment, consumer):
        active = deployment == self.selected
        with tempfile.TemporaryDirectory(dir=self.root) as scratch:
            store = self.store if active else Path(scratch) / "owner"
            if not active and self.store.exists():
                shutil.copytree(self.store, store)
            executable = Path(__file__).with_name("dependency_probe.py").resolve()
            command = [
                sys.executable, "-I", str(executable), str(self.revision_dir(deployment.revision)),
                str(store), str(self.root / "r"), consumer.name,
            ]
            reply = subprocess.run(command, capture_output=True, text=True, timeout=10, check=False)
        if reply.returncode:
            raise AssertionError(f"Pinned synthetic delivery failed for {consumer.name}: {reply.stderr}")
        value = json.loads(reply.stdout)
        if active:
            self.active_deliveries.append((deployment.revision, consumer.name, value))
        replacement = {"agent-browser": "[browser]", "scrapaper": "[paper]"}[consumer.name]
        return value == [replacement + " [shared]", replacement + " shared-marker"]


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

    def test_pinned_install_upgrade_and_rollback_preserve_both_consumers(self):
        self.owner = PinnedOwner(self.owner.root / "pinned")
        self.dependency = SharedDependency(self.owner, self.browser)
        self.assertEqual(self.dependency.doctor().state, "missing")
        self.assertEqual(self.dependency.ensure(PINNED_PRIOR).state, "installed")
        self.assertEqual(self.owner.snapshot().active.revision, PINNED_PRIOR)
        self.assertEqual(self.dependency.ensure(PINNED_CURRENT).state, "reused")
        self.assertFalse(self.owner.revision_dir(PINNED_CURRENT).exists())

        self.assertEqual(self.dependency.upgrade(PINNED_PRIOR, PINNED_CURRENT).state, "upgraded")
        self.assertEqual(self.owner.snapshot().active.revision, PINNED_CURRENT)
        self.assertEqual(self.owner.snapshot().previous.revision, PINNED_PRIOR)

        self.assertEqual(self.dependency.rollback(PINNED_CURRENT, PINNED_PRIOR).state, "rolled-back")
        self.assertEqual(self.owner.snapshot().active.revision, PINNED_PRIOR)
        self.assertEqual(self.owner.snapshot().previous.revision, PINNED_CURRENT)
        self.assertEqual(self.owner.active_deliveries, [
            (revision, name, [expected + " [shared]", expected + " shared-marker"])
            for revision in (PINNED_PRIOR, PINNED_PRIOR, PINNED_CURRENT, PINNED_PRIOR)
            for name, expected in (("scrapaper", "[paper]"), ("agent-browser", "[browser]"))
        ])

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
