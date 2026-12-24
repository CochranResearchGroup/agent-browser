"""Serve on a separate private socket accessible only to the operator dashboard."""


class OperatorStatus:
    def __init__(self, owner, browser, tab, session, *, editor_url=None):
        """Bind the editor destination supplied by the trusted supervisor.

        The dashboard validates the deployment URL before exposing it as a link.
        Neither page metadata nor operator request fields select the URL.
        """
        if not all(type(x) is str and x for x in (owner, browser, tab)):
            raise ValueError("missing operator binding")
        self.binding = dict(owner=owner, browserId=browser, tabId=tab)
        self.session = session
        self.editor_url = editor_url

    def _command(self, request, deliver):
        return deliver(self.command(request))

    def command(self, request):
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
