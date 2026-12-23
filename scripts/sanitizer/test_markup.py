import unittest
from test_protected import fixture


class MarkupTest(unittest.TestCase):
    def test_nested_record_and_unsupported_markup(self):
        with fixture() as (session, page, _):
            run = session.command
            page.set_content("""<title>Demo</title><section aria-label="Record">
                <ul><li title="MarkerABC &amp; more">MarkerABC</li></ul>
                <p>Visible &lt;field&gt;</p></section>""")
            rows = run(["snapshot"])["result"]
            ref = next(r["ref"] for r in rows if r.get("name") == "Record")
            get = ["get", "html", ref]
            self.assertEqual(run(get), {"result":
                '<ul><li title="Customer &amp; more">Customer</li></ul><p>Visible &lt;field&gt;</p>'})
            for content in ("<!--MarkerABC-->", '<script type="application/json">{"MarkerABC":1}</script>',
                            '<input type=hidden value=MarkerABC>', '<p data-MarkerABC="value">safe</p>',
                            '<div hidden>MarkerABC</div>', '<span>Marker</span>ABC',
                            '<img src="https://example.invalid/MarkerABC">'):
                page.locator("section").evaluate("(el, x) => el.innerHTML=x", content)
                self.assertEqual(run(get), {"refused": True})
