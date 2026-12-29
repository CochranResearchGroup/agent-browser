"""Deliver one protected viewport screenshot and its protected page fields."""
import base64
from contextlib import suppress
from io import BytesIO

from PIL import Image
from sanitizer.delivery import Refused


def _activation(broker, user):
    with broker.lock:
        # Broker restarts keep the rules and lazily establish a new delivery fence.
        if user not in broker._activations:
            broker._invalidate(user)
        revision = broker._activations[user]
        mode = broker._protection(user)["state"]
        return f"{revision}:{mode}"


def _validate_image(result, frame):
    if type(result) is not dict or set(result) not in ({"jpeg"}, {"jpeg", "messages"}):
        raise Refused()
    messages = result.get("messages", [])
    if (type(result["jpeg"]) is not str or type(messages) is not list
            or any(type(message) is not str for message in messages)):
        raise Refused()
    jpeg = base64.b64decode(result["jpeg"], validate=True)
    with Image.open(BytesIO(frame), formats=["PNG"]) as original:
        with Image.open(BytesIO(jpeg), formats=["JPEG"]) as protected:
            if protected.size != original.size:
                raise Refused()
            protected.load()


def screenshot(host, argv):
    """Bind both parts to the same page and broker activation before returning either."""
    if argv != ["screenshot"]:
        raise Refused()

    broker, user = host.broker, host.identity.user
    with suppress(Exception):
        with host.target() as (cdp, key, check):
            version = host.start_delivery()
            capture = cdp.send("Page.captureScreenshot", {
                "format": "png", "captureBeyondViewport": False, "fromSurface": True,
            })
            frame = base64.b64decode(capture["data"], validate=True)
            image = host.deliver(key, frame, check, record=False, activation=version)
            _validate_image(image, frame)
            fields = {"url": key[-2], "title": key[-1]}
            metadata = host.deliver(key, fields, check, record=False, activation=version)
            if (type(metadata) is not dict or metadata.keys() != fields.keys()
                    or any(type(value) is not str for value in metadata.values())):
                raise Refused()
            with broker.lock:
                check()
                if _activation(broker, user) != version:
                    raise Refused()
                host.record_delivery(version)
            return {**image, "metadata": metadata}
    raise Refused()
