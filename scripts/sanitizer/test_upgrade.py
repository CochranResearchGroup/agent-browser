"""Check coordinated update offers against owner state and qualified combinations."""

import json
import os
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from dependency import Consumer, Deployment, SharedDependency, SharedState
from test_dependency import IsolatedOwner
from upgrade import ReleaseSet, offer


class CoordinatedOfferTest(unittest.TestCase):
    def test_offers_qualified_upgrade_and_reverse_without_switching_shared_service(self):
        with TemporaryDirectory() as directory:
            owner = IsolatedOwner(Path(directory))
            owner.consumers += (Consumer("remote-view", frozenset({1})),)
            browser = Consumer("agent-browser", frozenset({1}))
            self.assertEqual(SharedDependency(owner, browser).ensure("first").state, "installed")
            current = ReleaseSet("browser-old", Deployment("first", 1), "sdk-old")
            sdk = ReleaseSet("browser-old", current.sanitizer, "sdk-new")
            service = ReleaseSet("browser-old", Deployment("second", 1), "sdk-new")
            candidate = ReleaseSet("browser-new", service.sanitizer, "sdk-new")
            before = owner.snapshot()

            result = offer(owner.snapshot, current, candidate, {current, sdk, service, candidate},
                           asba_application="scrapaper", owner_generation=before.generation)

            self.assertEqual(result.state, "offered")
            self.assertEqual(result.upgrade, (sdk, service, candidate))
            self.assertEqual(result.rollback, (service, sdk, current))
            self.assertEqual(result.owner_generation, before.generation)
            self.assertEqual(owner.snapshot(), before)
            self.assertFalse((owner.root / "second.py").exists())

    def test_final_compatibility_alone_cannot_offer_an_unsafe_intermediate(self):
        shared = Deployment("first", 1)
        current = ReleaseSet("browser-old", shared, "sdk-old")
        candidate = ReleaseSet("browser-new", shared, "sdk-new")
        owner = SharedState(5, shared, None, (Consumer("scrapaper", frozenset({1})),))

        result = offer(lambda: owner, current, candidate, {current, candidate},
                       asba_application="scrapaper", owner_generation=5)

        self.assertEqual(result.state, "incompatible")
        self.assertEqual(result.upgrade, ())
        self.assertEqual(result.rollback, ())

    def test_changed_consumer_roster_requires_another_review(self):
        current = ReleaseSet("browser-old", Deployment("first", 1), "sdk")
        candidate = ReleaseSet("browser-old", Deployment("second", 1), "sdk")
        before = SharedState(5, current.sanitizer, None, (Consumer("scrapaper", frozenset({1})),))
        now = SharedState(6, current.sanitizer, None, before.consumers + (
            Consumer("new-peer", frozenset({1})),
        ))
        snapshots = iter((before, now))

        result = offer(snapshots.__next__, current, candidate, {current, candidate},
                       asba_application="scrapaper", owner_generation=5)

        self.assertEqual(result.state, "changed")
        self.assertEqual(result.upgrade, ())

    def test_unrelated_consumer_incompatibility_blocks_service_switch(self):
        current = ReleaseSet("browser", Deployment("first", 1), "sdk-old")
        candidate = ReleaseSet("browser", Deployment("second", 2), "sdk-new")
        intermediate = ReleaseSet("browser", current.sanitizer, "sdk-new")
        owner = SharedState(5, current.sanitizer, None, (
            Consumer("scrapaper", frozenset({1, 2})),
            Consumer("unrelated", frozenset({1})),
        ))

        result = offer(lambda: owner, current, candidate, {current, intermediate, candidate},
                       asba_application="scrapaper", owner_generation=5)

        self.assertEqual(result.state, "incompatible")
        self.assertEqual(result.upgrade, ())

    def test_operator_command_receives_review_from_owner_only(self):
        shared = {"revision": "1" * 40, "protocol": 1}
        current = {"agentBrowser": "2" * 40, "sanitizer": shared, "asbaSdk": "3" * 64}
        candidate = current | {"asbaSdk": "4" * 64}
        with TemporaryDirectory() as directory:
            root = Path(directory)
            inventory = root / "inventory.json"
            review = root / "review.json"
            inventory.write_text(json.dumps({
                "schema": "agent-browser.sanitizer-inventory.v1", "owner": "fixture",
                "generation": 6, "asbaApplication": "scrapaper",
                "active": shared | {"editorSocket": str(root / "editor"), "serviceUid": os.geteuid()},
                "previous": None,
                "consumers": [{"name": "scrapaper", "protocols": [1]}],
            }))
            review.write_text(json.dumps({
                "schema": "agent-browser.sanitizer-upgrade.v1", "owner": "fixture",
                "asbaApplication": "scrapaper", "ownerGeneration": 6,
                "current": current, "candidate": candidate,
                "qualified": [current, candidate],
            }))
            for file in (inventory, review):
                file.chmod(0o600)
            original = (inventory.read_bytes(), review.read_bytes())
            command = [
                sys.executable, str(Path(__file__).with_name("upgrade.py")),
                "--owner", "fixture", "--inventory", str(inventory), "--reviewed-releases", str(review),
            ]
            result = subprocess.run(command, check=False, capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            reported = json.loads(result.stdout)
            self.assertEqual(reported["state"], "offered")
            self.assertEqual(reported["owner_generation"], 6)
            self.assertEqual(reported["upgrade"][0]["asba_sdk"], candidate["asbaSdk"])
            self.assertEqual(reported["rollback"][0]["asba_sdk"], current["asbaSdk"])
            self.assertEqual((inventory.read_bytes(), review.read_bytes()), original)
            self.assertFalse((root / "editor").exists())

            changed = json.loads(inventory.read_text())
            inventory.write_text(json.dumps(changed | {"generation": 7}))
            result = subprocess.run(command, check=False, capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(json.loads(result.stdout)["state"], "changed")
            self.assertEqual(json.loads(result.stdout)["upgrade"], [])

            review.chmod(0o644)
            result = subprocess.run(command, check=False, capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 2)
            self.assertIn("invalid or unavailable reviewed release record", result.stderr)
