"""Read prior observations using the admitted session and original owner."""
import base64
from contextlib import nullcontext
from dataclasses import replace
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image

from gateway import Runtime, Session
from retained import RetainedObservation, RetainedSource
from settings import SettingsChange, SettingsStore
from test_protected import fixture


RECORD = "9a29c06201b149f6a184a88aa2ef019b"
READ = ["retained", "read", RECORD]
WITHHELD = {"refused": "retained_observation_withheld"}


class RetainedTest(unittest.TestCase):
    def test_prior_download_uses_current_rules_and_source_permission(self):
        with TemporaryDirectory() as directory:
            path = Path(directory)
            settings = SettingsStore(path / "settings", "demo")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            original = path / "retained.txt"
            allowed = True

            def owner_read(record):
                if record != RECORD or not allowed:
                    raise PermissionError()
                return nullcontext(RetainedObservation(
                    record, "download", "text/plain", "demo", "demo",
                    "https://example.invalid/demo", "Demo", original.read_text, lambda: allowed))

            with fixture(runtime=runtime, retained=RetainedSource("demo", owner_read)) as (session, page, broker):
                page.route("**/retained-text", lambda route: route.fulfill(
                    content_type="application/octet-stream",
                    body="Keep MarkerABC and Public control",
                    headers={"Content-Disposition": 'attachment; filename="retained.txt"'}))
                page.evaluate("""() => document.body.insertAdjacentHTML('beforeend',
                    '<a href="/retained-text">Get text file</a>')""")
                with page.expect_download() as download:
                    page.get_by_text("Get text file").click()
                original.write_bytes(download.value.path().read_bytes())
                original.chmod(0o600)
                original_bytes = original.read_bytes()

                self.assertIn("MarkerABC", session.command(READ)["result"]["observation"])
                settings.change(SettingsChange("global", "on"), source="cli")
                broker.activate("demo", [{"app": "agent-browser", "profile_ids": ["demo"], "rules": [
                    {"search": "MarkerABC", "replace": "Current"},
                ]}])
                self.assertEqual(session.command(READ), {"result": {
                    "kind": "download", "contentType": "text/plain",
                    "observation": "Keep Current and Public control",
                }})
                allowed = False
                self.assertEqual(session.command(READ), WITHHELD)
                settings.change(SettingsChange("master", "off"), source="cli")
                self.assertEqual(session.command(READ), WITHHELD)
                self.assertEqual(original.read_bytes(), original_bytes)
                self.assertEqual(original.stat().st_mode & 0o777, 0o600)


    def test_history_diagnostics_and_job_result_use_the_capture_origin(self):
        stored = {}
        source = RetainedSource("demo", lambda record: nullcontext(stored.get(record)))
        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            with fixture(runtime=runtime, retained=source) as (session, page, broker):
                messages = []
                page.on("console", lambda message: messages.append(message.text))
                page.evaluate("""() => {
                    document.title = 'Captured report';
                    history.pushState({text: 'History MarkerABC'}, '', '/retained');
                    console.error('Diagnostic MarkerABC');
                }""")
                artifacts = {
                    "history": page.evaluate("history.state"),
                    "diagnostic": {"text": messages[0]},
                    "job-result": {"text": page.locator("button").inner_text()},
                }
                for number, (kind, data) in enumerate(artifacts.items(), 1):
                    record = f"{number:032x}"
                    path = Path(directory) / (record + ".json")
                    path.write_text(json.dumps(data), encoding="utf-8")
                    stored[record] = RetainedObservation(
                        record, kind, "application/json", "demo", "demo",
                        page.url, page.title(),
                        lambda path=path: json.loads(path.read_text(encoding="utf-8")), lambda: True)
                    self.assertIn("MarkerABC", json.dumps(
                        session.command(["retained", "read", record])))

                settings.change(SettingsChange("global", "on"), source="cli")
                page.goto("https://example.invalid/demo")
                self.assertEqual(page.title(), "Demo")
                broker.activate("demo", [{
                    "app": "agent-browser", "profile_ids": ["demo"],
                    "scope": {
                        "url": {"value": "example.invalid/retained", "mode": "simple", "match_case": True},
                        "title": {"value": "Captured report", "mode": "simple", "match_case": True},
                    },
                    "rules": [{"search": "MarkerABC", "replace": "Current"}],
                }])
                for number, (kind, original) in enumerate(artifacts.items(), 1):
                    record = f"{number:032x}"
                    with self.subTest(kind=kind):
                        self.assertEqual(session.command(["retained", "read", record]), {"result": {
                            "kind": kind, "contentType": "application/json",
                            "observation": {"text": original["text"].replace("MarkerABC", "Current")},
                        }})
                        self.assertEqual(stored[record].read(), original)

                broker.activate("demo", [{"rules": [
                    {"search": "MarkerABC", "action": "withhold"},
                ]}])
                self.assertEqual(session.command(["retained", "read", record]), WITHHELD)
                self.assertEqual(stored[record].read(), artifacts["job-result"])

    def test_retained_image_mask_and_revocation_before_publication(self):
        png = b""
        allowed = True

        def lease(record):
            return nullcontext(RetainedObservation(
                record, "image", "image/png", "demo", "demo", "https://example.invalid/demo",
                "Demo", lambda: png, lambda: allowed))

        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            with fixture(runtime=runtime, retained=RetainedSource("demo", lease)) as (session, page, broker):
                page.evaluate("""() => {
                    document.body.innerHTML = '<div style="position:absolute;left:20px;top:20px;'
                    + 'width:100px;height:100px;background:red"></div>';
                }""")
                path = Path(directory) / "prior.png"
                page.screenshot(path=path)
                png = path.read_bytes()
                self.assertEqual(session.command(READ), {"result": {
                    "kind": "image", "contentType": "image/png",
                    "observation": {"base64": base64.b64encode(png).decode()},
                }})
                settings.change(SettingsChange("global", "on"), source="cli")
                broker.activate("demo", [{
                    "app": "agent-browser", "profile_ids": ["demo"],
                    "rules": [{"region": [20, 20, 120, 120], "action": "mask"}],
                }])
                self.assertTrue(session.command(["sanitizer", "status"])["result"]["enabled"])
                host = session.host
                publish = host.publish

                def revoke_before_publish(result, deliver):
                    nonlocal allowed
                    allowed = False
                    return publish(result, deliver)

                host.publish = revoke_before_publish
                self.assertEqual(session.command(READ), WITHHELD)
                self.assertIsNone(host.last_delivery)
                host.publish = publish
                allowed = True
                response = session.command(READ)["result"]
                self.assertEqual(response["contentType"], "image/jpeg")
                jpeg = base64.b64decode(response["observation"]["jpeg"], validate=True)
                with Image.open(BytesIO(jpeg)) as protected, Image.open(path) as original:
                    self.assertEqual(protected.size, original.size)
                    self.assertLess(max(protected.getpixel((70, 70))), 32)
                    self.assertEqual(original.getpixel((70, 70)), (255, 0, 0))
                self.assertEqual(path.read_bytes(), png)

    def test_disabled_retrieval_needs_no_processor_and_keeps_independent_access(self):
        allowed = True
        record = RetainedObservation(
            RECORD, "history", "text/plain", "demo", "durable-profile",
            "https://example.invalid/demo", "", lambda: "MarkerABC", lambda: allowed)
        session = Session("durable-profile", None, runtime=Runtime(isolated=lambda: True),
                          retained=RetainedSource("demo", lambda _: nullcontext(record)))
        self.assertEqual(session.command(READ)["result"]["observation"], "MarkerABC")
        allowed = False
        self.assertEqual(session.command(READ), WITHHELD)

    def test_ambiguous_or_unsupported_records_do_not_read_originals(self):
        reads = []
        record = RetainedObservation(
            RECORD, "history", "text/plain", "demo", "durable-profile",
            "https://example.invalid/demo", "", lambda: reads.append(True), lambda: True)
        session = Session("durable-profile", None, runtime=Runtime(isolated=lambda: True),
                          retained=RetainedSource("demo", lambda _: nullcontext(record)))
        good = record
        for invalid in (None, replace(good, id="1" * 32), replace(good, profile=None),
                        replace(good, profile="same-label-replacement"), replace(good, title=None),
                        replace(good, url=None), replace(good, owner="peer"),
                        replace(good, mime="application/octet-stream"),
                        replace(good, authorized=lambda: False)):
            with self.subTest(record=invalid):
                record = invalid
                self.assertEqual(session.command(READ), WITHHELD)
        self.assertEqual(session.command(["retained", "read", "../other"]), WITHHELD)
        self.assertEqual(session.command([*READ, "--original"]), WITHHELD)
        self.assertEqual(reads, [])
