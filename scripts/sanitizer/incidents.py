"""Trusted supervisor incident controls for a protected browser runtime."""

from sanitizer.delivery import Refused

from gateway import Policy, Runtime, Session


class IncidentRuntime(Runtime):
    """Admit sessions through open_session and forward trusted broker notices here.

    The supervisor owns the runtime and its command endpoint. An exposed
    runtime cannot be reconfigured. Broker containment keeps its session
    identities revoked. Recovery requires a new agent and browser context.
    """

    def __init__(self, policy=Policy(), *, isolated, settings=None):
        super().__init__(policy, isolated=isolated, settings=settings)
        self._bindings = set()
        self._quarantined = False

    @staticmethod
    def _binding(host):
        if host is None:
            return None
        return host.broker, host.identity.session

    def open_session(self, profile, ordinary, *, host=None, authorize=lambda enabled: True):
        binding = self._binding(host)
        with self._lock:
            session = Session(profile, ordinary, host=host, runtime=self, authorize=authorize)
            if binding is not None:
                self._bindings.add(binding)
            return session

    def _configure(self, session, policy, host):
        binding = self._binding(host)
        with self._lock:
            super()._configure(session, policy, host)
            if binding is not None:
                self._bindings.add(binding)

    def _fence(self, exposed=None):
        with self._lock:
            if self._quarantined or (exposed is not None and exposed not in self._bindings):
                return ()
            self._quarantined = True
            self._usable = False
            self._generation += 1
            return tuple(binding for binding in self._bindings if binding != exposed)

    @staticmethod
    def _revoke(bindings):
        receipts = []
        failed = False
        for broker, session in bindings:
            try:
                receipts.append(broker.expose(session))
            except Exception:
                # Attempt every binding. The runtime stays fenced if storage fails.
                failed = True
        if failed:
            raise Refused()
        return tuple(receipts)

    def contain(self):
        """Fence command delivery, revoke attached sessions and notify via the broker."""
        return self._revoke(self._fence())

    def on_exposure(self, broker, notice):
        """Handle metadata from a trusted broker's post-revocation callback."""
        return self._revoke(self._fence((broker, notice["session"])))
