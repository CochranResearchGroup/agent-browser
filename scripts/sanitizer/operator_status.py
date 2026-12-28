"""Serve on a separate private socket accessible only to the operator dashboard."""


import sqlite3

from overrides import suspension_seconds
from settings import SettingsChange, SettingsDenied, identifier


class OperatorSettings:
    """Owner settings control; profiles come from the trusted browser catalog."""

    def __init__(self, store, *, profiles):
        self.store = store
        self.owner = store.owner
        self.profiles = tuple(sorted(set(profiles)))
        if not all(map(identifier, self.profiles)):
            raise ValueError("invalid settings profile binding")

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
        if (type(request) is not dict or request.get("owner") != self.owner
                or request.get("action") != "settings"):
            return {"refused": True}
        fields = set(request) - {"owner", "action"}
        if not fields:
            return self.read()
        has_profile = request.get("setting") in ("profile", "standing-override")
        profile_fields = {"profile"} if has_profile else set()
        if fields != {"setting", "value", "revision"} | profile_fields:
            return {"refused": True}
        revision = request["revision"]
        if type(revision) is not int or revision < 0:
            return {"refused": True}
        if request["setting"] == "revoke-override":
            return self.revoke_override(request["value"], revision=revision)
        if request["setting"] == "suspend-global":
            return self.suspend_global(suspension_seconds(request["value"]),
                                       source="dashboard", revision=revision)
        try:
            change = SettingsChange(request["setting"], request["value"], request.get("profile"))
        except (TypeError, ValueError):
            return {"refused": True}
        return self.apply(change, source="dashboard", revision=revision)

    def read(self):
        try:
            with self.store.snapshot(activity=True) as settings:
                return {"result": settings.project(self.profiles)}
        except (OSError, sqlite3.Error, ValueError):
            return {"refused": True}

    def suspend_global(self, seconds, **authority):
        try:
            settings = self.store.suspend_global(seconds, **authority)
        except SettingsDenied as denial:
            return {"refused": str(denial)}
        except (OSError, sqlite3.Error, ValueError):
            return {"refused": True}
        if settings is None:
            return {"refused": "settings_changed"}
        return {"result": settings.project(self.profiles)}

    def revoke_override(self, id_, *, revision=None):
        try:
            settings = self.store.revoke_override(id_, revision=revision)
        except (OSError, sqlite3.Error, ValueError):
            return {"refused": True}
        if settings is None:
            return {"refused": "settings_changed"}
        return {"result": settings.project(self.profiles)}

    def apply(self, change, *, source, agent=None, revision=None, authorize=None,
              decision=None):
        if change.profile is not None and change.profile not in self.profiles:
            return {"refused": True}
        try:
            settings = self.store.change(change, source=source, agent=agent, revision=revision,
                                         authorize=authorize, decision=decision)
        except SettingsDenied as denial:
            return {"refused": str(denial)}
        except (OSError, sqlite3.Error, ValueError):
            return {"refused": True}
        if settings is None:
            return {"refused": "settings_changed"}
        return {"result": settings.project(self.profiles)}


class OperatorSetup:
    """Provide owner-bound setup diagnostics before any browser or tab exists."""

    def __init__(self, owner, diagnostics, *, integration_enabled):
        if type(owner) is not str or not owner or not callable(integration_enabled):
            raise ValueError("missing operator setup binding")
        self.binding = dict(owner=owner, action="setup")
        self.diagnostics = diagnostics
        self.integration_enabled = integration_enabled

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
        if request != self.binding:
            return {"refused": True}
        enabled = self.integration_enabled()
        if type(enabled) is not bool:
            return {"refused": True}
        return {"result": self.diagnostics.status(integration_enabled=enabled)}


class OperatorStatus:
    def __init__(self, owner, browser, tab, session, *, editor_url=None, preview_url=None,
                 setup=None, settings=None):
        """Bind operator destinations supplied by the trusted supervisor.

        The dashboard validates deployment URLs before exposing links. The optional
        preview destination must serve the same page binding as this session.
        Neither page metadata nor operator request fields select these URLs.
        """
        if not all(type(x) is str and x for x in (owner, browser, tab)):
            raise ValueError("missing operator binding")
        if setup is not None and setup.binding["owner"] != owner:
            raise ValueError("setup and session owners must match")
        if settings is not None and (settings.owner != owner or not session.uses_settings(settings.store)):
            raise ValueError("settings must match the bound owner and runtime")
        self.binding = dict(owner=owner, browserId=browser, tabId=tab)
        self.session = session
        self.editor_url = editor_url
        self.preview_url = preview_url
        self.setup = setup
        self.settings = settings

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
        if self.settings is not None and type(request) is dict and request.get("action") == "settings":
            return self.settings.command(request)
        if self.setup is not None and request == self.setup.binding:
            return self.setup.command(request)
        if request != self.binding:
            return {"refused": True}
        status = self.session.command(["sanitizer", "status"]).get("result")
        if not status:
            return {"refused": True}
        enabled = status["enabled"]
        connected = status["connected"]
        protection = status.get("protection") if enabled else None
        editor_url = self.editor_url if connected or not enabled else None
        result = dict(enabled=enabled, connected=connected, protection=protection,
                      lastDelivery=status.get("lastDelivery"), editorUrl=editor_url)
        if connected and self.preview_url is not None:
            result["previewUrl"] = self.preview_url
        return {"result": result}
