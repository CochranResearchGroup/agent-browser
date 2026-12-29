"""Trusted Chromium adapter in the Sanitizer delivery service."""
import secrets
import socket
import stat
from contextlib import ExitStack, contextmanager, suppress
from pathlib import Path

from playwright.sync_api import Error as PlaywrightError
from sanitizer import delivery
from sanitizer.agent_browser import _identity
from sanitizer.delivery import BLOCKED, Identity, ON, Refused
from sanitizer_client import redeem
from forms import form
from markup import markup
from images import screenshot, _activation, _validate_image


# The previously qualified P318 broker has no profile-aware capture API.
_validate_profile = getattr(delivery, "_valid_profile_id", None)


def profile_scope(profile_id):
    """Use the installed Sanitizer's rule selectors for capture and preview."""
    return {"profile_id": profile_id} if _validate_profile is not None else {}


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
        self._profile_id = None
        self._capture_activation = None
        self._reference_scope = None
        self._delivery_version = None
        self._endpoint_identity = None
        self._connection_epoch = 0
        self._restoration_pending = False
        self._inflight_epoch = None
        self._delivery_epoch = None
        self._delivery_target = None
        self._delivery_resources = None
        self._recheck_observation = None
        self._observed = False

    def bind_profile(self, profile_id):
        """Accept the supervisor's stable profile once for this browser host."""
        if (self._profile_id not in (None, profile_id)
                or (_validate_profile is not None and not _validate_profile(profile_id))):
            raise ValueError("protected browser profile binding mismatch")
        self._profile_id = profile_id

    def fence_references(self, admission, generation):
        """Keep references valid only within the issuing admission and generation."""
        current = (admission, generation)
        if current != self._reference_scope:
            self.refs.clear()
            self._reference_version = None
            self._reference_scope = current

    def connected(self):
        with self.broker.lock:
            endpoint = None
            if self.broker.grants.get(self.grant) == self.agent and not self.page.is_closed():
                endpoint = self._probe_endpoint()
            if endpoint is None or (self._endpoint_identity is not None
                                    and endpoint != self._endpoint_identity):
                self._restoration_pending = True
            if endpoint != self._endpoint_identity:
                self._endpoint_identity = endpoint
                self._connection_epoch += 1
                self.refs.clear()
                self._reference_version = None
            return endpoint is not None

    def _probe_endpoint(self):
        """Require the restricted listener to answer and fence endpoint replacements."""
        path = Path(self.endpoint)

        def identity():
            info = path.lstat()
            if stat.S_ISSOCK(info.st_mode):
                return info.st_dev, info.st_ino, info.st_ctime_ns
            return None

        try:
            endpoint = identity()
            if endpoint is None:
                return None
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
                connection.settimeout(0.25)
                connection.connect(self.endpoint)
                # The v1 listener refuses an empty request before grant lookup.
                # This checks responsiveness without credentials or observation data.
                connection.sendall(b"{}\n")
                with connection.makefile("rb") as reply:
                    if reply.readline(64) == b'{"v":1,"refused":true}\n' and identity() == endpoint:
                        return endpoint
        except OSError:
            pass
        return None

    def status(self):
        with self.broker.lock:
            # Probe success proves responsiveness. Only a fresh delivery can
            # confirm that this tab's broker binding works after the outage.
            state = (BLOCKED if self._restoration_pending
                     else self.broker._protection(self.identity.user)["state"])
            return {"lastDelivery": self.last_delivery, "protection": state}

    @contextmanager
    def delivery_scope(self):
        """Keep document event monitoring alive until the gateway settles delivery."""
        with ExitStack() as resources:
            self._delivery_resources = resources
            try:
                yield
            finally:
                self._delivery_resources = None
                self._recheck_observation = None

    @contextmanager
    def target(self, *, observation=True):
        """Fence reloads and same-URL history changes during observation."""
        if (not self.connected()
                or self._inflight_epoch not in (None, self._connection_epoch)):
            raise Refused()
        epoch = self._connection_epoch
        cdp = self.page.context.new_cdp_session(self.page)

        def detach():
            with suppress(PlaywrightError):
                cdp.detach()

        changes = []
        with ExitStack() as resources:
            resources.callback(detach)
            for event in ("frameStartedNavigating", "frameStartedLoading", "frameNavigated",
                          "navigatedWithinDocument", "frameAttached", "javascriptDialogOpening"):
                cdp.on("Page." + event, lambda _: changes.append(True))
            cdp.send("Page.enable")
            key = _identity(cdp)

            def check():
                if (_identity(cdp) != key or self.authorize(*key[-2:]) is not True
                        or changes or not self.connected() or epoch != self._connection_epoch):
                    raise Refused()

            check()
            yield cdp, key, check
            if observation and self._delivery_resources is not None:
                self._delivery_target = key
                self._delivery_resources.enter_context(resources.pop_all())
                self._recheck_observation = check

    def start_delivery(self):
        self._capture_activation = None
        return _activation(self.broker, self.identity.user)

    def deliver(self, key, data, check, *, record=True, activation=None):
        check()
        version = self._delivery_version if activation is None else activation
        if _activation(self.broker, self.identity.user) != version:
            raise Refused()
        scope = profile_scope(self._profile_id)
        ref, self._capture_activation = self.broker.capture(
            self.identity, data, page=dict(url=key[-2], title=key[-1]), context="browser",
            with_activation=True, activation=self._capture_activation, **scope)
        result = redeem(self.endpoint, self.grant, ref)
        check()
        if record:
            self.record_delivery(version)
        return result

    def record_delivery(self, version):
        self._observed = True
        self._delivery_version = version

    @contextmanager
    def _publication(self, version, epoch):
        with self.broker.lock:
            if (not self.connected() or epoch != self._connection_epoch
                    or version != _activation(self.broker, self.identity.user)):
                raise Refused()
            yield

    def _reject_publication(self, deliver):
        self.refs.clear()
        self._reference_version = None
        return deliver({"refused": True})

    def publish(self, result, deliver):
        """Serialize activation changes with the final agent handoff."""
        return self._publish_current(result, lambda response, _: deliver(response), deliver,
                                     record=True)

    def retain_delivery(self, result, retain):
        """Stage a result only as long as its original capture remains qualified."""
        return self._publish_current(result, retain, lambda response: retain(response, None),
                                     record=False)

    def _publish_current(self, result, deliver, refuse, *, record):
        version, epoch = self._delivery_version, self._delivery_epoch
        with ExitStack() as locks:
            try:
                locks.enter_context(self._publication(version, epoch))
                if self._recheck_observation is not None:
                    self._recheck_observation()
                timestamp = None
                if record and self._observed and version.endswith(":" + ON):
                    low, high = self.broker._now()
                    timestamp = (low + high) / 2
            except Exception:
                return self._reject_publication(refuse)
            response = deliver(result, (version, epoch, self._delivery_target, self._observed))
            if record and self._observed and self._delivery_target is not None:
                self._restoration_pending = False
            if timestamp is not None:
                self.last_delivery = timestamp
            return response

    def publish_retained(self, fence, result, deliver):
        """Recheck the same processor activation and target before delayed delivery."""
        version, epoch, target, observed = fence
        with ExitStack() as locks:
            try:
                locks.enter_context(self._publication(version, epoch))
                if target is not None:
                    _, current, check = locks.enter_context(self.target(observation=False))
                    if current != target:
                        raise Refused()
                    check()
                timestamp = None
                if observed and version.endswith(":" + ON):
                    low, high = self.broker._now()
                    timestamp = (low + high) / 2
            except Exception:
                return self._reject_publication(deliver)
            response = deliver(result)
            if observed and target is not None:
                self._restoration_pending = False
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
        with self.target(observation=False) as (cdp, key, check):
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
        return self._observe(lambda: self._dispatch(argv))

    def dispatch_retained(self, observation):
        """Apply current rules using the retained source's original page."""
        if self._profile_id is None or observation.profile != self._profile_id:
            raise Refused()

        def observation_delivery():
            data = observation.content()
            result = self.deliver((observation.url, observation.title), data, observation.check)
            if observation.mime == "image/png":
                _validate_image(result, data)
            self._recheck_observation = observation.check
            return observation.reply(result, protected=True)

        return self._observe(observation_delivery)

    def _observe(self, execute):
        if not self.connected():
            raise Refused()
        version = self.start_delivery()
        if version != self._reference_version:
            self.refs.clear()
        self._delivery_version = version
        self._delivery_target = None
        self._observed = False
        self._inflight_epoch = self._connection_epoch
        try:
            result = execute()
            self._delivery_epoch = self._inflight_epoch
            return result
        finally:
            self._inflight_epoch = None

    def _dispatch(self, argv):
        if argv[0] == "screenshot":
            return screenshot(self, argv)
        if argv in (["get", "title"], ["get", "url"]):
            with self.target() as (_, key, check):
                return self.deliver(key, key[-1] if argv[1] == "title" else key[-2], check)
        if argv == ["get", "page"]:
            # Open reports both page fields from one fenced capture.
            with self.target() as (_, key, check):
                result = self.deliver(key, {"url": key[-2], "title": key[-1]}, check)
                if (type(result) is not dict or result.keys() != {"url", "title"}
                        or any(type(value) is not str for value in result.values())):
                    raise Refused()
                return result
        if len(argv) == 3 and argv[:2] == ["get", "html"]:
            return markup(self, argv[2])
        if argv[0] in {"get", "is", "fill", "type"}:
            return form(self, argv)
        if argv == ["snapshot"]:
            return self.snapshot()
        if len(argv) == 2 and argv[0] == "click":
            return self.click(argv[1])
        raise Refused()
