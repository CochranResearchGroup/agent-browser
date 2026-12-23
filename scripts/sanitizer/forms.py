"""Fixed operations on a previously authorized DOM node in an isolated world."""
from sanitizer.delivery import Refused

_OPERATION = """function(action, arg) {
    if (!(this instanceof HTMLElement) || !this.isConnected) throw Error();
    const visible = !!this.getClientRects().length && getComputedStyle(this).visibility === 'visible';
    if (action === 'visible') return visible;
    if (!visible || this.matches('input[type=password],input[type=hidden]')) throw Error();
    if (action === 'text') return this.innerText;
    if (action === 'attr') return this.getAttribute(arg);
    if (!this.matches('textarea,input:not([type]),input[type=text],input[type=email],input[type=search],input[type=tel],input[type=url]')) throw Error();
    if (action === 'value') return this.value;
    if (this.matches(':disabled, :read-only')) throw Error();
    this.value = action === 'type' ? this.value + arg : arg;
    this.dispatchEvent(new Event('input', {bubbles: true}));
    this.dispatchEvent(new Event('change', {bubbles: true}));
    return true;
}"""


def element_call(cdp, key, node, check, function, args):
    world = cdp.send("Page.createIsolatedWorld", {"frameId": key[1]})
    obj = cdp.send("DOM.resolveNode", {
        "backendNodeId": node, "executionContextId": world["executionContextId"]
    })["object"]
    check()
    reply = cdp.send("Runtime.callFunctionOn", {
        "objectId": obj["objectId"], "functionDeclaration": function,
        "arguments": [{"value": arg} for arg in args], "returnByValue": True})
    if "exceptionDetails" in reply:
        raise Refused()
    return reply["result"]["value"]


def form(host, argv):
    match argv:
        case ["get", "attr", ref, arg] if arg in {"title", "aria-label", "placeholder", "alt"}:
            action = "attr"
        case ["get", ("text" | "value") as action, ref]:
            arg = None
        case ["is", "visible", ref]:
            action, arg = "visible", None
        case [("fill" | "type") as action, ref, arg]:
            pass
        case _:
            raise Refused()
    bound, node = host.refs[ref]
    with host.target() as (cdp, key, check):
        if key != bound:
            raise Refused()
        value = element_call(cdp, key, node, check, _OPERATION, [action, arg])
        if action in ("type", "fill", "visible"):
            if type(value) is not bool:
                raise Refused()
            if action == "visible":
                check()
            return value
        if type(value) is not str:
            raise Refused()
        return host.deliver(key, value, check)
