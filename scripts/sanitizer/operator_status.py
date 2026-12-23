"""Serve on a separate private socket accessible only to the operator dashboard."""


class OperatorStatus:
    def __init__(self, owner, browser, tab, session):
        if not all(type(x) is str and x for x in (owner, browser, tab)):
            raise ValueError("missing operator binding")
        self.binding = dict(owner=owner, browserId=browser, tabId=tab)
        self.session = session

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
        protection = None
        if enabled:
            protection = status.get("protection") if connected else "Unavailable · Blocked"
        return {"result": dict(enabled=enabled, connected=connected, protection=protection,
                               lastDelivery=status.get("lastDelivery"))}
