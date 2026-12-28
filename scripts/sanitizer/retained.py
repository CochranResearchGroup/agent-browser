"""Read retained browser observations through the original source owner's lease."""
import base64
from dataclasses import dataclass
import json
import re
from typing import Callable, ContextManager
from urllib.parse import urlsplit


WITHHELD = "retained_observation_withheld"
_KINDS = frozenset({"download", "diagnostic", "history", "image", "job-result"})
_LIMIT = 1_000_000


def record_id(value):
    """The admitted client supplies an opaque reference, never a path or scope."""
    return type(value) is str and re.fullmatch(r"[0-9a-f]{32}", value) is not None


@dataclass(frozen=True)
class RetainedSource:
    """An authenticated supervisor's lease opener for the admitted recipient."""

    owner: str
    lease: Callable[[str], ContextManager["RetainedObservation"]]

    def __post_init__(self):
        if type(self.owner) is not str or not self.owner or not callable(self.lease):
            raise ValueError("invalid retained observation source")


@dataclass(frozen=True)
class RetainedObservation:
    """Source-attested provenance and read access, held through final delivery.

    The source binds the original owner, durable profile ID, URL and title at
    capture or from independent custody evidence. The lease must revalidate
    the exact current recipient's existing access, the original version and
    retention lifetime. A grant or an opaque ID alone is insufficient.
    """
    id: str
    kind: str
    mime: str
    owner: str
    profile: str
    url: str
    title: str
    read: Callable[[], object]
    authorized: Callable[[], bool]

    def check(self):
        if self.authorized() is not True:
            raise PermissionError(WITHHELD)

    def qualify(self, expected_id, owner, profile):
        """Validate capture provenance before asking the source for any content."""
        if (self.id != expected_id or self.owner != owner or self.profile != profile
                or self.kind not in _KINDS or type(self.title) is not str
                or len(self.title) > 8192 or type(self.url) is not str
                or not 0 < len(self.url) <= 8192 or any(ord(c) <= 32 for c in self.url)):
            raise ValueError(WITHHELD)
        url = urlsplit(self.url)
        if url.scheme not in ("https", "http") or not url.hostname or url.username is not None:
            raise ValueError(WITHHELD)
        self.check()

    def content(self):
        """Read bounded inline content. Unknown formats require owner recovery."""
        if self.mime not in ("text/plain", "application/json", "image/png"):
            raise ValueError(WITHHELD)
        data = self.read()
        if self.mime == "text/plain" and type(data) is str:
            size = len(json.dumps(data))
        elif self.mime == "application/json" and type(data) in (dict, list):
            # Copy from owner custody. Non-JSON objects stay out of the result.
            encoded = json.dumps(data, allow_nan=False)
            size = len(encoded)
            data = json.loads(encoded)
        elif self.mime == "image/png" and type(data) is bytes:
            size = len(data)
            if not data.startswith(b"\x89PNG\r\n\x1a\n"):
                raise ValueError(WITHHELD)
        else:
            raise ValueError(WITHHELD)
        if size > _LIMIT:
            raise ValueError(WITHHELD)
        self.check()
        return data

    def reply(self, data, *, protected):
        mime = self.mime
        if mime == "image/png":
            if protected:
                mime = "image/jpeg"
            else:
                data = {"base64": base64.b64encode(data).decode("ascii")}
        return {"kind": self.kind, "contentType": mime, "observation": data}
