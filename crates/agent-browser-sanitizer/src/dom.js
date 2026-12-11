((patterns, key) => {
    const changes = [];
    const expected = new Set();
    const originals = new Set();
    const visibleText = [];
    const roots = [document];
    const expressions = patterns.map(([replacement, source, domain]) =>
        [replacement, new RegExp(source, "gi"), domain]
    );
    let pending = true;
    const restore = () => {
        if (!pending) return;
        pending = false;
        delete globalThis[key];
        for (const { node, property, previous, next } of changes) {
            if (node[property] === next) node[property] = previous;
        }
    };
    const consider = (node, property) => {
        const previous = node[property];
        if (typeof previous !== "string") return;
        let next = previous;
        for (const [replacement, pattern, domain] of expressions) {
            const replaced = next.replace(pattern, (match, prefix) => {
                const delimiter = domain ? prefix : "";
                originals.add(match.slice(delimiter.length));
                return delimiter + replacement;
            });
            if (replaced !== next) expected.add(replacement);
            next = replaced;
        }
        if (next !== previous) changes.push({ node, property, previous, next });
    };
    const visible = element => {
        const style = element.ownerDocument.defaultView.getComputedStyle(element);
        return element.getClientRects().length !== 0 && style.visibility === "visible";
    };
    try {
        for (const root of roots) {
            if (root.nodeType === 9 && !root.body) return { ok: false };
            const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
            for (let node = walker.nextNode(); node; node = walker.nextNode()) {
                if (node.nodeType === Node.TEXT_NODE) {
                    const parent = node.parentElement;
                    if (parent && !parent.closest("script,style,noscript,template") && visible(parent)) {
                        visibleText.push(node);
                        consider(node, "data");
                    }
                    continue;
                }
                if (!visible(node)) continue;
                const tag = node.localName;
                if (["canvas", "img", "image", "video", "object", "embed"].includes(tag)
                    || (tag === "input" && node.type === "image")) return { ok: false };
                if (["iframe", "frame"].includes(tag)) {
                    if (!node.contentDocument) return { ok: false };
                    roots.push(node.contentDocument);
                }
                if (node.shadowRoot) roots.push(node.shadowRoot);
                const view = node.ownerDocument.defaultView;
                const style = view.getComputedStyle(node);
                if ([style.backgroundImage, style.maskImage, style.borderImageSource, style.listStyleImage]
                    .some(value => value && /url\(/i.test(value))) return { ok: false };
                for (const pseudo of ["::before", "::after"]) {
                    const content = view.getComputedStyle(node, pseudo).content;
                    if (content && !["none", "normal", '""', "''"].includes(content)) return { ok: false };
                }
                if (tag === "input" && node.type !== "password") {
                    // Programmatic edits to form values can affect a running page.
                    if ([node.value, node.placeholder].some(value =>
                        expressions.some(([, pattern]) => {
                            pattern.lastIndex = 0;
                            return pattern.test(value);
                        })
                    )) return { ok: false };
                }
                if (tag === "textarea" && expressions.some(([, pattern]) => {
                    pattern.lastIndex = 0;
                    const valueMatches = pattern.test(node.value);
                    pattern.lastIndex = 0;
                    return valueMatches || pattern.test(node.placeholder);
                })) return { ok: false };
            }
        }
        globalThis[key] = restore;
        // Backstop restoration if cancellation discards a pending transport call.
        setTimeout(restore, 45000);
        for (const { node, property, next } of changes) node[property] = next;
        const rendered = roots.filter(root => root.nodeType === 9).map(root => root.body.innerText);
        const text = rendered.concat(visibleText.map(node => node.data)).join("\n");
        return { ok: true, expected: [...expected], originals: [...originals], text };
    } catch (_) {
        restore();
        return { ok: false };
    }
})
