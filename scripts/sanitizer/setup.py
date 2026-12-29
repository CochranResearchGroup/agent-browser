"""Read-only shared Sanitizer setup diagnostics for trusted operators."""

from dependency import OwnerUnavailable


_GUIDANCE = {
    "unconfigured": "Ask the Sanitizer owner to bind the shared ASBA deployment and its "
                    "private diagnostics interface to the Agent Browser supervisor.",
    "absent": "Ask the Sanitizer owner to install a reviewed release that supports every "
              "consumer, then bind the Agent Browser supervisor to the shared deployment.",
    "compatible": "Reuse the shared deployment. Verify the Agent Browser binding and check "
                  "for a successful protected delivery.",
    "incompatible": "Ask the Sanitizer owner to coordinate a reviewed release that supports "
                    "Agent Browser and all existing consumers.",
    "unreachable": "Check the Sanitizer owner connection and the private diagnostics binding, "
                   "then run setup diagnostics again.",
    "changed": "The shared deployment changed while checking it. Run setup diagnostics again.",
}


class SetupDiagnostics:
    """Project owner-supplied deployment and application status without changing it."""

    def __init__(self, *, snapshot=None, asba_application=None, editor_for=None):
        """Bind the ASBA deployment owner snapshot and its private Sanitizer editor client.

        The supervisor supplies the exact ASBA application from its deployment
        inventory. The editor client factory must bind the supplied deployment
        revision to the same owner, using the private management listener.
        """
        self.snapshot = snapshot
        self.asba_application = asba_application
        self.editor_for = editor_for

    def status(self, *, integration_enabled):
        if self.snapshot is None:
            return _result(integration_enabled, "unconfigured")
        try:
            return self._discover(integration_enabled)
        except (OwnerUnavailable, OSError):
            return _result(integration_enabled, "unreachable")

    def _discover(self, integration_enabled):
        state = self.snapshot()
        if state.active is None:
            return _result(integration_enabled, "absent")
        if self.editor_for is None or not any(
            consumer.name == self.asba_application for consumer in state.consumers
        ):
            return _result(integration_enabled, "unconfigured")
        if state.active.protocol != 1 or any(
            state.active.protocol not in consumer.protocols for consumer in state.consumers
        ):
            return _result(integration_enabled, "incompatible")
        try:
            editor = self.editor_for(state.active)
            rows = editor("connections", environment="production")
        except Exception:
            # The private editor client intentionally coalesces I/O and access failures.
            raise OwnerUnavailable from None
        registration, connectivity, last = _application_status(rows)
        if self.snapshot() != state:
            return _result(integration_enabled, "changed")
        return _result(integration_enabled, "compatible", registration, connectivity, last)


def _application_status(rows):
    if type(rows) is not list or any(type(row) is not dict for row in rows):
        raise OwnerUnavailable
    applications = [row for row in rows if row.get("application") == "agent-browser"]
    if not applications:
        return "unregistered", "unknown", None
    if len(applications) != 1:
        raise OwnerUnavailable
    application = applications[0]
    status = application.get("status")
    if status not in ("connected", "disconnected", "uncertain"):
        raise OwnerUnavailable
    last = application.get("last_protected_delivery")
    if last is not None and (type(last) not in (int, float) or not 0 <= last <= 8_640_000_000_000):
        raise OwnerUnavailable
    return "registered", "unknown" if status == "uncertain" else status, last


def _result(enabled, installation, registration="unknown", connectivity="unknown", last=None):
    return dict(integrationEnabled=enabled, installation=installation,
                registration=registration, connectivity=connectivity,
                lastProtectedDelivery=last, guidance=_GUIDANCE[installation])


class ProductionDiagnostics:
    """Read the production broker already mounted by Sanitizer's trusted host."""

    def __init__(self, owner, management):
        self.owner = owner
        self.management = management
        self.broker = management.environments["production"]

    def current(self):
        return self.management.environments.get("production") is self.broker

    def status(self, *, integration_enabled):
        from inspect import signature

        try:
            if not self.current():
                return _result(integration_enabled, "changed")
            if "profile_id" not in signature(self.broker.capture).parameters:
                return _result(integration_enabled, "incompatible")
            rows = self.broker.connections(self.owner)
            registration, connectivity, last = _application_status(rows)
            if registration != "registered":
                return _result(integration_enabled, "incompatible")
            if not self.current():
                return _result(integration_enabled, "changed")
            return _result(integration_enabled, "compatible", registration, connectivity, last)
        except Exception:
            # A stopped service may have already closed its private database.
            return _result(integration_enabled, "unreachable")
