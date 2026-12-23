"""Serialize a limited inert fragment after processing its text as one observation."""
from html import escape

from forms import element_call
from sanitizer.delivery import Refused

_TREE = """function() {
    const fields = [], tags = new Set(['div','section','p','ul','ol','li','table',
        'thead','tbody','tr','td','th','dl','dt','dd','h1','h2','h3']);
    let count = 0;
    function visit(el, depth) {
        if (++count > 512 || depth > 12 || !el.checkVisibility() || el.shadowRoot)
            throw Error();
        const tag = el.localName;
        if (!tags.has(tag) || el.namespaceURI !== 'http://www.w3.org/1999/xhtml')
            throw Error();
        const out = [];
        if (depth) {
            out.push('<' + tag);
            for (const attr of el.attributes) {
                if (attr.name !== 'title') throw Error();
                out.push(' title="', fields.push(attr.value)-1, '"');
            }
            out.push('>');
        }
        for (const child of el.childNodes) {
            if (child.nodeType === Node.ELEMENT_NODE) out.push(...visit(child, depth+1));
            else if (child.nodeType !== Node.TEXT_NODE) throw Error();
            else if (child.data.trim()) {
                if (el.childNodes.length !== 1) throw Error();
                out.push(fields.push(child.data)-1);
            }
        }
        if (depth) out.push('</' + tag + '>');
        return out;
    }
    return [visit(this, 0), fields];
}"""


def markup(host, ref):
    bound, node = host.refs[ref]
    with host.target() as (cdp, key, check):
        if key != bound:
            raise Refused()
        tokens, fields = element_call(cdp, key, node, check, _TREE, [])
        if not fields:
            raise Refused()
        protected = host.deliver(key, fields, check)
        if type(protected) is not list or len(protected) != len(fields):
            raise Refused()
        return "".join(escape(protected[t]) if type(t) is int else t for t in tokens)
