"""Synthetic Chromium, restricted redemption, and real OCR screenshot checks."""
import base64
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from PIL import Image
from sanitizer.delivery import Refused
from sanitizer.observation_sanitizer import tesseract_lines

from images import screenshot
from test_protected import fixture


class ImageTest(unittest.TestCase):
    def test_screenshot_returns_only_decoded_protected_pair(self):
        with fixture() as (session, page, broker), TemporaryDirectory() as directory:
            output = Path(directory) / "screenshot.jpg"
            page.locator("body").evaluate(
                """body => body.innerHTML =
                '<div style="font: bold 52px Arial; position: absolute; left: 40px; top: 40px">'
                + 'PUBLIC ALPHASECRET</div>'
                + '<div style="position: absolute; left: 188px; top: 148px; '
                + 'width: 120px; height: 60px; background: red"></div>'"""
            )
            broker.activate("demo", [{"rules": [
                {"search": "ALPHASECRET", "action": "mask"},
                {"search": "example.invalid", "replace": "safe.invalid"},
                {"region": [188, 148, 308, 208], "action": "mask"},
            ]}])
            recognize = broker.recognize
            observations = []

            def before_processing(frame):
                self.assertEqual(list(output.parent.iterdir()), [])
                self.assertIsNone(session.host.last_delivery)
                lines = tuple(recognize(frame))
                observations.extend(word for line in lines for word, _ in line)
                return lines

            broker.recognize = before_processing
            result = session.command(["screenshot"])["result"]
            self.assertIn("ALPHASECRET", observations)
            self.assertEqual(result["metadata"], {"url": "https://safe.invalid/demo", "title": "Demo"})
            jpeg = base64.b64decode(result["jpeg"], validate=True)
            with Image.open(BytesIO(jpeg), formats=["JPEG"]) as image:
                image.load()
                self.assertEqual(image.size, (1280, 720))
                self.assertLess(image.crop((200, 160, 288, 192)).convert("L").getextrema()[1], 30)
            words = [word for line in tesseract_lines(jpeg) for word, _ in line]
            self.assertIn("PUBLIC", words)
            self.assertNotIn("ALPHASECRET", words)
            self.assertEqual(list(output.parent.iterdir()), [])
            with self.assertRaises(Refused):
                screenshot(session.host, ["screenshot", str(output)])
            self.assertFalse(output.exists())
            self.assertFalse(broker.pending)
            self.assertEqual(session.host.last_delivery, 10.5)

    def assert_pair_refused(self, host, broker):
        self.assertIsNone(host.last_delivery)
        with self.assertRaises(Refused):
            screenshot(host, ["screenshot"])
        self.assertIsNone(host.last_delivery)
        self.assertFalse(broker.pending)

    def test_failed_ocr_withholds_metadata_and_image(self):
        def failed_ocr(_):
            raise TimeoutError()

        with fixture(recognize=failed_ocr) as (session, _, broker):
            self.assert_pair_refused(session.host, broker)

    def test_same_url_reload_during_ocr_withholds_capture(self):
        with fixture() as (session, page, broker):
            page.locator("button").evaluate("button => button.style.font = '52px Arial'")
            recognize = broker.recognize
            captured = []

            def reload_during_ocr(frame):
                captured.append(True)
                page.reload()
                return recognize(frame)

            broker.recognize = reload_during_ocr
            self.assert_pair_refused(session.host, broker)
            self.assertEqual(captured, [True])
            self.assertEqual(page.url, "https://example.invalid/demo")

    def test_image_success_and_metadata_policy_refusal_withhold_pair(self):
        with fixture() as (session, page, broker):
            page.locator("button").evaluate("button => button.style.font = '52px Arial'")
            broker.activate("demo", [{"rules": [
                {"search": "MarkerABC", "action": "mask"},
                {"search": "example.invalid", "action": "withhold"},
            ]}])
            deliver = session.host.deliver
            images_redeemed = []

            def record_image_result(key, data, check, **kwargs):
                result = deliver(key, data, check, **kwargs)
                if type(data) is bytes:
                    images_redeemed.append("jpeg" in result)
                return result

            session.host.deliver = record_image_result
            self.assert_pair_refused(session.host, broker)
            self.assertEqual(images_redeemed, [True])

    def test_rule_activation_between_parts_withholds_pair(self):
        with fixture() as (session, page, broker):
            page.locator("button").evaluate("button => button.style.font = '52px Arial'")
            deliver = session.host.deliver
            activations = []

            def activate_after_image(key, data, check, **kwargs):
                result = deliver(key, data, check, **kwargs)
                if type(data) is bytes:
                    broker.activate("demo", [{"rules": [
                        {"search": "MarkerABC", "replace": "Updated"},
                    ]}])
                    activations.append(True)
                return result

            session.host.deliver = activate_after_image
            self.assert_pair_refused(session.host, broker)
            self.assertEqual(activations, [True])

    def test_invalid_encoded_image_withholds_pair(self):
        with fixture() as (session, _, broker):
            session.host.deliver = lambda *_args, **_kwargs: {"jpeg": "bm90LWEtanBlZw=="}
            self.assert_pair_refused(session.host, broker)
