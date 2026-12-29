"""Test selection-bound status and the shared editor's operator boundary."""

from dataclasses import replace
from types import SimpleNamespace
import unittest

from fastapi import FastAPI, Request
from fastapi.testclient import TestClient

from dashboard_operator import DashboardOperator, DashboardTarget
from handoff import ViewerSelection
from operator_status import OperatorStatus


class DashboardSelectionTest(unittest.TestCase):
    def test_context_requires_the_current_authenticated_selection(self):
        selected = DashboardTarget("browser", "tab", "task", "target", "profile", "one")
        document = ("target", "frame", "loader", "https://fixture.invalid/page", "Fixture")
        session = SimpleNamespace(command=lambda _: {"result": {
            "enabled": True, "connected": True, "protection": "On", "lastDelivery": None,
        }})
        status = OperatorStatus("owner", "browser", "tab", session)

        class Supervisor:
            def dispatch(self, operation):
                return operation(self)

            def operator_session(self):
                return status, None

            def selection(self, generation):
                return ViewerSelection("owner", "browser", "agent-browser", "task", "profile",
                                       document, generation)

        dashboard = DashboardOperator("owner", Supervisor().dispatch, lambda: selected,
                                      editor_origin="https://editor.test")
        app = FastAPI()

        def principal(request: Request):
            return request.cookies.get("fixture_operator")

        def manage(*_, **__):
            return {"revision": "fixture"}

        manage.owner = "owner"
        dashboard.mount(app, manage, principal)
        request = {"owner": "owner", "browserId": "browser", "tabId": "tab"}
        result = dashboard.command(request)["result"]
        self.assertEqual(result["selection"], {
            "browserId": "browser", "tabId": "tab", "sessionId": "task",
            "targetId": "target", "profileId": "profile",
        })
        editor = result["editorUrl"]
        previews = result["previewUrl"]
        self.assertEqual(dashboard.command(request | {"tabId": "elsewhere"}), {"refused": True})
        self.assertEqual(dashboard.command(request | {"owner": "agent"}), {"refused": True})

        with TestClient(app, base_url="https://editor.test") as http:
            self.assertEqual(http.get(editor, headers={"x-fixture-agent": "owner"}).status_code, 403)
            self.assertEqual(http.get(previews).status_code, 403)
            http.cookies.set("fixture_operator", "owner")
            self.assertEqual(http.get(editor).status_code, 200)
            self.assertEqual(http.get(previews).status_code, 200)
            self.assertEqual(http.get(previews.removesuffix("diagnostics") + "compare").status_code, 403)

            document = ("target", "frame", "new-loader", "https://fixture.invalid/page", "Fixture")
            self.assertEqual(http.get(editor).status_code, 403)
            self.assertEqual(http.get(previews).status_code, 403)
            refreshed = dashboard.command(request)["result"]["editorUrl"]
            self.assertNotEqual(refreshed, editor)
            self.assertEqual(http.get(refreshed).status_code, 200)

            selected = replace(selected, epoch="reconnect")
            self.assertEqual(http.get(refreshed).status_code, 403)
            reconnected = dashboard.command(request)["result"]["editorUrl"]
            self.assertNotEqual(reconnected, refreshed)
            self.assertEqual(http.get(reconnected).status_code, 200)

            selected = replace(selected, target_id="other-target")
            self.assertEqual(dashboard.command(request), {"refused": True})
            self.assertEqual(http.get(reconnected).status_code, 403)
