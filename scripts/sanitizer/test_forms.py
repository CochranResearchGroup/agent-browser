"""Public form workflow, including hostile selectors and a human sign-in."""
import json
import unittest
from test_protected import fixture


class FormsTest(unittest.TestCase):
    def test_read_and_fill_by_reference(self):
        with fixture(recognize=lambda _: self.fail("OCR on DOM")) as (session, page, _):
            page.set_content("""<title>Demo</title>
              <label>Name<input title="MarkerABC" value="MarkerABC"></label>
              <button>MarkerABC</button>""")
            run = session.command
            rows = run(["snapshot"])["result"]
            field = next(x["ref"] for x in rows if x["role"] == "textbox")
            button = next(x["ref"] for x in rows if x["role"] == "button")
            self.assertEqual(run(["get", "text", button]), {"result": "Customer"})
            self.assertEqual(run(["get", "attr", field, "title"]), {"result": "Customer"})
            self.assertEqual(run(["get", "value", field]), {"result": "Customer"})
            self.assertEqual(run(["is", "visible", field]), {"result": True})
            self.assertIn("result", run(["fill", field, "Hello"]))
            self.assertIn("result", run(["type", field, " world"]))
            self.assertEqual(page.locator("input").input_value(), "Hello world")
            for argv in (["get", "attr", field, "data-secret"], ["get", "value", "[value^=M]"],
                         ["eval", "document.title"], ["get", "text", button, "extra"],
                         ["find", "text", "MarkerABC"], ["is", "checked", field]):
                self.assertEqual(run(argv), {"refused": True})
            page.set_content('<title>Demo</title><input type=password aria-label="Password">')
            page.fill("input", "PrivateSynthetic")
            response = run(["snapshot"])
            self.assertNotIn("PrivateSynthetic", json.dumps(response))
            password = next(x["ref"] for x in response["result"] if x.get("name") == "Password")
            self.assertEqual(run(["get", "value", password]), {"refused": True})
            self.assertEqual(page.input_value("input"), "PrivateSynthetic")
