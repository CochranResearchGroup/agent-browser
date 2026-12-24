"""Serve on a separate private socket accessible only to the operator dashboard."""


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
    def __init__(self, owner, browser, tab, session, *, editor_url=None, setup=None):
        """Bind the editor destination supplied by the trusted supervisor.

        The dashboard validates the deployment URL before exposing it as a link.
        Neither page metadata nor operator request fields select the URL.
        """
        if not all(type(x) is str and x for x in (owner, browser, tab)):
            raise ValueError("missing operator binding")
        if setup is not None and setup.binding["owner"] != owner:
            raise ValueError("setup and session owners must match")
        self.binding = dict(owner=owner, browserId=browser, tabId=tab)
        self.session = session
        self.editor_url = editor_url
        self.setup = setup

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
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
        return {"result": dict(enabled=enabled, connected=connected, protection=protection,
                               lastDelivery=status.get("lastDelivery"), editorUrl=self.editor_url)}
