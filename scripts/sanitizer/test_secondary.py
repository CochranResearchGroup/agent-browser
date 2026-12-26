import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from gateway import Runtime
from settings import SettingsChange, SettingsStore
from test_protected import fixture


class SecondaryTest(unittest.TestCase):
    def test_earlier_unprotected_observations_are_withheld_after_enabling(self):
        with TemporaryDirectory() as directory:
            settings = SettingsStore(Path(directory) / "settings", "demo")
            runtime = Runtime(isolated=lambda: True, settings=settings)
            with fixture(runtime=runtime) as (session, page, _):
                page.route("**/fixture-download", lambda route: route.fulfill(
                    content_type="application/octet-stream", body="MarkerABC",
                    headers={"Content-Disposition": 'attachment; filename="MarkerABC.txt"'}))
                console, errors, network = [], [], []
                page.on("console", lambda message: console.append(message.text))
                page.on("pageerror", lambda failure: errors.append(str(failure)))
                page.on("request", lambda request: network.append(request.url))
                page.evaluate("""() => {
                    document.title = 'MarkerABC';
                    history.pushState({data: 'MarkerABC'}, '', '/MarkerABC');
                    console.log('Public control', 'MarkerABC');
                    window.dispatchEvent(new ErrorEvent('error', {message: 'MarkerABC'}));
                    setTimeout(() => {throw new Error('MarkerABC');});
                }""")
                page.evaluate("fetch('/MarkerABC?probe=Public')")
                page.evaluate("""() => document.body.insertAdjacentHTML('beforeend',
                    '<a href="/fixture-download">Download fixture</a>')""")
                with page.expect_download() as download:
                    page.get_by_text("Download fixture").click()
                retained = {
                    ("console",): console,
                    ("errors",): errors,
                    ("network", "requests"): network,
                    ("download", "@e1"): download.value.path().read_text(),
                    ("artifact", "read", "fixture"): download.value.suggested_filename,
                    ("history",): page.evaluate("history.state"),
                }

                def ordinary(argv):
                    return retained[tuple(argv)]

                session.ordinary = ordinary
                run = session.command
                for argv in retained:
                    with self.subTest(mode="disabled", argv=argv):
                        self.assertIn("MarkerABC", json.dumps(run(list(argv))))
                self.assertIn("Public control", json.dumps(run(["console"])))
                settings.change(SettingsChange("global", "on"), source="cli")
                for argv in retained:
                    with self.subTest(mode="enabled", argv=argv):
                        self.assertEqual(run(list(argv)), {"refused": True})
                settings.change(SettingsChange("master", "off"), source="cli")
                self.assertEqual(run(["history"]), {"result": {"data": "MarkerABC"}})

    def test_metadata_and_history(self):
        with fixture() as (session, page, broker):
            host = session.host
            host.authorize = lambda url, title: url.startswith("https://example.invalid/")
            page.goto("https://example.invalid/MarkerABC")
            page.evaluate("document.title='MarkerABC'")
            run = session.command
            self.assertEqual(run(["get", "title"]), {"result": "Customer"})
            self.assertEqual(run(["get", "url"]), {"result": "https://example.invalid/Customer"})
            for args in (["console"], ["errors"], ["network", "requests"], ["download", "@e1"],
                         ["trace", "start"], ["cookies"], ["history"], ["storage", "local"],
                         ["screenshot", "raw.png"], ["service", "diagnostics"], ["state", "save"],
                         ["eval", "throw new Error('MarkerABC')"], ["auth", "show"], ["pdf"]):
                self.assertEqual(run(args), {"refused": True})
            page.evaluate("console.log('MarkerABC')")
            self.assertNotIn("MarkerABC", json.dumps(run(["sanitizer", "status"])))
            self.assertFalse(broker.pending)
            self.assertFalse(host.refs)
            def fail(*args):
                raise RuntimeError("MarkerABC")
            host.authorize = fail
            self.assertEqual(run(["get", "title"]), {"refused": True})
