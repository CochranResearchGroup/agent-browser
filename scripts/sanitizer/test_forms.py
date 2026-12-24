"""Public form workflow, including hostile selectors and a human sign-in."""
import json
import unittest
from test_protected import fixture


class FormsTest(unittest.TestCase):
    def test_browser_trusted_input_stays_on_the_original_field(self):
        with fixture() as (session, page, _):
            page.set_content("""<title>Demo</title>
              <label>Name <input id="name" value="MarkerABC"></label>
              <label>Other <input id="other" value="Keep" autofocus></label>
              <label>Readonly <input readonly value="Still"></label>
              <label>Secret <input type="password"></label>
              <script>
                window.inputs = [];
                document.addEventListener("input", (event) => {
                  if (event.isTrusted) inputs.push([event.target.id, event.target.value]);
                });
              </script>""")
            run = session.command
            rows = run(["snapshot"])["result"]
            fields = {x.get("name"): x["ref"] for x in rows if x["role"] == "textbox"}
            name = fields["Name"]
            self.assertEqual(run(["fill", name, "Hello"]), {"result": True})
            self.assertEqual(run(["type", name, " world"]), {"result": True})
            self.assertEqual(run(["fill", name, ""]), {"result": True})
            self.assertEqual(page.evaluate("window.inputs"),
                             [["name", "Hello"], ["name", "Hello world"], ["name", ""]])
            self.assertEqual(page.locator("#other").input_value(), "Keep")
            self.assertEqual(run(["type", fields["Readonly"], "extra"]), {"refused": True})
            self.assertEqual(run(["fill", fields["Secret"], "secret"]), {"refused": True})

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
