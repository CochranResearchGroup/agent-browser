"""Trusted supervisor incident controls for a protected browser runtime."""

from sanitizer.delivery import Refused

from gateway import Policy, Runtime, Session


class IncidentRuntime(Runtime):
    """Track protected bindings from admission and accept trusted broker notices.

    The supervisor owns the runtime and its command endpoint. An exposed
    runtime cannot be reconfigured. Broker containment keeps its session
    identities revoked. Recovery requires a new agent and browser context.
    """

    def __init__(self, policy=Policy(), *, isolated, settings=None):
        super().__init__(policy, isolated=isolated, settings=settings)
        # A late exposure notice can name a delivery made by a departed task.
        self._bindings = set()
        self._quarantined = False
        self._observers = {}

    def observe_containment(self, session, observer):
        """Attach a private grant withdrawal to this session's incident fence."""
        with self._lock:
            if self._quarantined or session not in self._sessions:
                return False
            self._observers.setdefault(session, []).append(observer)
            return True

    def _close(self, session):
        with self._lock:
            observers = self._observers.pop(session, ())
        try:
            for observer in observers:
                observer("cancelled")
        finally:
            super()._close(session)

    @staticmethod
    def _binding(host):
        if host is None:
            return None
        return host.broker, host.identity.session

    def open_session(self, profile, ordinary, *, host=None, authorize=lambda enabled: True,
                     retained=None):
        return Session(profile, ordinary, host=host, runtime=self, authorize=authorize,
                       retained=retained)

    def _admit(self, session, requested):
        binding = self._binding(session._host)
        with self._lock:
            super()._admit(session, requested)
            if binding is not None:
                self._bindings.add(binding)

    def _configure(self, session, policy, host):
        binding = self._binding(host)
        with self._lock:
            super()._configure(session, policy, host)
            if binding is not None:
                self._bindings.add(binding)

    def _fence(self, exposed=None):
        with self._lock:
            if self._quarantined or (exposed is not None and exposed not in self._bindings):
                return (), ()
            self._quarantined = True
            self._usable = False
            self._generation += 1
            bindings = tuple(binding for binding in self._bindings if binding != exposed)
            observers = tuple(observer for seat in self._observers.values() for observer in seat)
            self._observers.clear()
            return bindings, observers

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

    def _contain(self, exposed=None):
        bindings, observers = self._fence(exposed)
        failed = False
        for observer in observers:
            try:
                observer("contained")
            except Exception:
                # A journal failure cannot restore the quarantined admission.
                failed = True
        receipts = self._revoke(bindings)
        if failed:
            raise Refused()
        return receipts

    def contain(self):
        """Fence delivery, revoke attached grants and notify via the broker."""
        return self._contain()

    def on_exposure(self, broker, notice):
        """Handle metadata from a trusted broker's post-revocation callback."""
        return self._contain((broker, notice["session"]))
