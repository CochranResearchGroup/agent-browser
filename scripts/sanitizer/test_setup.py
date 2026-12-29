"""Exercise setup through the trusted supervisor and operator interfaces."""

import unittest
from types import SimpleNamespace

from dependency import Consumer, Deployment, OwnerUnavailable, SharedState
from gateway import Runtime, Session
from setup import ProductionDiagnostics, SetupDiagnostics


class SetupTest(unittest.TestCase):
    def test_unreachable_owner_does_not_establish_absence(self):
        def unavailable():
            raise OwnerUnavailable("private owner endpoint")

        diagnostics = SetupDiagnostics(snapshot=unavailable)
        status = diagnostics.status(integration_enabled=True)
        self.assertEqual(status["installation"], "unreachable")
        self.assertNotIn("private owner endpoint", str(status))

    def test_changed_owner_snapshot_discards_old_connection_evidence(self):
        active = Deployment("asba-release", 1)
        consumers = (Consumer("asba-fixture", frozenset({1})),)
        states = iter((SharedState(1, active, None, consumers),
                       SharedState(2, Deployment("next-asba-release", 1), active, consumers)))
        diagnostics = SetupDiagnostics(
            snapshot=lambda: next(states), asba_application="asba-fixture",
            editor_for=lambda _deployment: lambda *_args, **_kwargs: [
                {"application": "agent-browser", "status": "connected", "last_protected_delivery": 100},
            ],
        )
        status = diagnostics.status(integration_enabled=True)
        self.assertEqual(status["installation"], "changed")
        self.assertEqual(status["connectivity"], "unknown")
        self.assertIsNone(status["lastProtectedDelivery"])

    def test_incompatible_peer_is_reported_without_probing_or_replacing_it(self):
        state = SharedState(2, Deployment("other-asba-release", 1), None, (
            Consumer("asba-fixture", frozenset({1})),
            Consumer("another-asba", frozenset({2})),
        ))
        diagnostics = SetupDiagnostics(
            snapshot=lambda: state, asba_application="asba-fixture",
            editor_for=lambda _deployment: self.fail("incompatible deployment must stay untouched"),
        )
        status = diagnostics.status(integration_enabled=True)
        self.assertEqual(status["installation"], "incompatible")
        self.assertIsNone(status["lastProtectedDelivery"])

    def test_unrelated_deployment_cannot_substitute_for_the_configured_asba(self):
        state = SharedState(2, Deployment("unrelated-release", 1), None, (
            Consumer("another-asba", frozenset({1})),
        ))
        diagnostics = SetupDiagnostics(
            snapshot=lambda: state, asba_application="asba-fixture",
            editor_for=lambda _deployment: self.fail("unrelated deployment must stay untouched"),
        )
        self.assertEqual(diagnostics.status(integration_enabled=True)["installation"], "unconfigured")

    def test_shared_deployment_reports_registration_connection_and_delivery_separately(self):
        deployment = Deployment("qualified-asba-release", 1)
        reports = iter([
            [],
            [{"application": "agent-browser", "status": "disconnected",
              "last_protected_delivery": 100.5, "name": "private editor display name"}],
            [{"application": "agent-browser", "status": "connected",
              "last_protected_delivery": None}],
        ])

        def editor_for(selected):
            self.assertEqual(selected, deployment)

            def connections(action, **params):
                self.assertEqual((action, params), ("connections", {"environment": "production"}))
                return next(reports)

            return connections

        diagnostics = SetupDiagnostics(
            snapshot=lambda: SharedState(1, deployment, None,
                                         (Consumer("asba-fixture", frozenset({1})),)),
            asba_application="asba-fixture", editor_for=editor_for,
        )
        for registration, connectivity, last in (
            ("unregistered", "unknown", None),
            ("registered", "disconnected", 100.5),
            ("registered", "connected", None),
        ):
            with self.subTest(registration=registration, connectivity=connectivity):
                status = diagnostics.status(integration_enabled=True)
                self.assertEqual(status["installation"], "compatible")
                self.assertEqual(status["registration"], registration)
                self.assertEqual(status["connectivity"], connectivity)
                self.assertEqual(status["lastProtectedDelivery"], last)
                self.assertNotIn("private editor display name", str(status))

    def test_owner_confirmed_absence_guides_setup_without_installing(self):
        diagnostics = SetupDiagnostics(
            snapshot=lambda: SharedState(1, None, None, (Consumer("asba-fixture", frozenset({1})),)),
            asba_application="asba-fixture",
            editor_for=lambda _deployment: self.fail("no deployment can answer connections"),
        )
        status = diagnostics.status(integration_enabled=True)
        self.assertEqual(status["installation"], "absent")
        self.assertEqual(status["connectivity"], "unknown")
        self.assertIn("reviewed", status["guidance"])

    def test_unconfigured_installation_keeps_ordinary_evaluation_available(self):
        session = Session("fixture", lambda _argv: 42,
                          runtime=Runtime(isolated=lambda: True))

        self.assertEqual(session.command(["eval", "6 * 7"]), {"result": 42})
        self.assertEqual(SetupDiagnostics().status(integration_enabled=False), {
            "integrationEnabled": False,
            "installation": "unconfigured",
            "registration": "unknown",
            "connectivity": "unknown",
            "lastProtectedDelivery": None,
            "guidance": "Ask the Sanitizer owner to bind the shared ASBA deployment and its "
                        "private diagnostics interface to the Agent Browser supervisor.",
        })



class ProductionSetupTest(unittest.TestCase):
    def test_replaced_production_broker_cannot_keep_the_seat_current(self):
        service = SimpleNamespace(environments={"production": object()})
        diagnostics = ProductionDiagnostics("owner", service)
        self.assertTrue(diagnostics.current())
        service.environments["production"] = object()
        self.assertFalse(diagnostics.current())
        self.assertEqual(diagnostics.status(integration_enabled=True)["installation"], "changed")

    def test_site_only_broker_is_compatible_before_browser_connects(self):
        broker = SimpleNamespace(
            capture=lambda host, data, *, page: None,
            connections=lambda owner: [{"application": "agent-browser", "status": "disconnected"}],
        )
        service = SimpleNamespace(environments={"production": broker})
        status = ProductionDiagnostics("owner", service).status(integration_enabled=True)
        self.assertEqual((status["installation"], status["connectivity"]), ("compatible", "disconnected"))
