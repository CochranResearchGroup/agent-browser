"""Trusted Chromium adapter in the Sanitizer delivery service."""
import secrets
from contextlib import contextmanager
from pathlib import Path

from sanitizer.agent_browser import _identity
from sanitizer.delivery import Identity, ON, Refused
from sanitizer_client import redeem
from forms import form
from markup import markup
from images import screenshot, _activation


class BrowserHost:
    """One supervisor-selected page, one authenticated owner and one grant."""

    def __init__(self, broker, identity, page, endpoint, authorize):
        if identity.role != "host" or identity.app != "agent-browser":
            raise Refused()
        self.broker, self.identity, self.endpoint = broker, identity, endpoint
        self.page, self.authorize = page, authorize
        self.agent = Identity("agent", identity.user, identity.app, identity.session)
        self.grant = broker.grant(self.agent)
        self.refs = {}
        self.last_delivery = None
        self._reference_version = None
        self._runtime_generation = None
        self._delivery_version = None
        self._observed = False

    def fence_references(self, runtime, generation):
        """Discard host references issued before the current runtime generation."""
        current = (runtime, generation)
        if current != self._runtime_generation:
            self.refs.clear()
            self._reference_version = None
            self._runtime_generation = current

    def connected(self):
        with self.broker.lock:
            return (self.broker.grants.get(self.grant) == self.agent
                    and Path(self.endpoint).is_socket() and not self.page.is_closed())

    def status(self):
        with self.broker.lock:
            state = self.broker._protection(self.identity.user)["state"]
            return {"lastDelivery": self.last_delivery, "protection": state}

    @contextmanager
    def target(self):
        """Fence reloads and same-URL history changes during observation."""
        cdp = self.page.context.new_cdp_session(self.page)
        changes = []
        try:
            for event in ("frameStartedNavigating", "frameStartedLoading", "frameNavigated",
                          "navigatedWithinDocument", "frameAttached", "javascriptDialogOpening"):
                cdp.on("Page." + event, lambda _: changes.append(True))
            cdp.send("Page.enable")
            key = _identity(cdp)

            def check():
                if (_identity(cdp) != key or self.authorize(*key[-2:]) is not True
                        or changes or not self.connected()):
                    raise Refused()

            check()
            yield cdp, key, check
        finally:
            cdp.detach()

    def deliver(self, key, data, check, *, record=True, **kwargs):
        check()
        kwargs.setdefault("activation", self._delivery_version)
        ref, version = self.broker.capture(
            self.identity, data, page=dict(url=key[-2], title=key[-1]),
            with_activation=True, **kwargs)
        result = redeem(self.endpoint, self.grant, ref)
        check()
        if record:
            self.record_delivery(version)
        return result

    def record_delivery(self, version):
        self._observed = True
        self._delivery_version = version

    def publish(self, result, deliver):
        """Serialize activation changes with the final agent handoff."""
        version = self._delivery_version
        with self.broker.lock:
            try:
                if not self.connected() or version != _activation(self.broker, self.identity.user):
                    raise Refused()
                timestamp = None
                if self._observed and version.endswith(":" + ON):
                    low, high = self.broker._now()
                    timestamp = (low + high) / 2
            except Exception:
                return deliver({"refused": True})
            response = deliver(result)
            if timestamp is not None:
                self.last_delivery = timestamp
            return response

    def snapshot(self):
        self.refs.clear()
        with self.target() as (cdp, key, check):
            nodes = cdp.send("Accessibility.getFullAXTree")["nodes"]
            rows, targets = [], []
            for node in nodes:
                if node["ignored"]:
                    continue
                row = {k: node[k]["value"] for k in ("role", "name", "value") if k in node}
                if "role" not in row or not all(type(x) is str for x in row.values()):
                    raise Refused()
                rows.append(row)
                targets.append(node.get("backendDOMNodeId"))
            if not rows:
                raise Refused()
            result = self.deliver(key, rows, check)
            if type(result) is not list or len(result) != len(rows):
                raise Refused()
            refs = {}
            for row, target in zip(result, targets):
                if type(target) is int:
                    ref = "@e" + str(secrets.randbits(64))
                    row["ref"] = ref
                    refs[ref] = key, target
            self._reference_version = self._delivery_version
            self.refs = refs
            return result

    def click(self, ref):
        bound, node = self.refs.pop(ref)
        with self.target() as (cdp, key, check):
            if key != bound:
                raise Refused()
            obj = cdp.send("DOM.resolveNode", {"backendNodeId": node})["object"]
            check()
            reply = cdp.send("Runtime.callFunctionOn", {
                "objectId": obj["objectId"],
                "functionDeclaration": """function(){
                    if (!(this instanceof HTMLElement) || !this.isConnected ||
                        this.matches(':disabled') || !this.getClientRects().length) return false;
                    HTMLElement.prototype.click.call(this);
                    return true;
                }""", "returnByValue": True})
            if reply["result"].get("value") is not True:
                raise Refused()
            return {"clicked": True}

    def dispatch(self, argv):
        version = _activation(self.broker, self.identity.user)
        if version != self._reference_version:
            self.refs.clear()
        self._delivery_version = version
        self._observed = False
        return self._dispatch(argv)

    def _dispatch(self, argv):
        if argv[0] == "screenshot":
            return screenshot(self, argv)
        if argv in (["get", "title"], ["get", "url"]):
            with self.target() as (_, key, check):
                return self.deliver(key, key[-1] if argv[1] == "title" else key[-2], check)
        if len(argv) == 3 and argv[:2] == ["get", "html"]:
            return markup(self, argv[2])
        if argv[0] in {"get", "is", "fill", "type"}:
            return form(self, argv)
        if argv == ["snapshot"]:
            return self.snapshot()
        if len(argv) == 2 and argv[0] == "click":
            return self.click(argv[1])
        raise Refused()
