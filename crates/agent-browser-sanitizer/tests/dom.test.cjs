const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const script = fs.readFileSync(path.join(__dirname, "../src/dom.js"), "utf8");

function fixture(opaqueTag) {
    const style = { visibility: "visible", content: "none" };
    const paragraph = {
        nodeType: 1,
        localName: "p",
        getClientRects: () => [1],
        closest: () => null,
    };
    const original = "fixture@example.test and ACS";
    const text = { nodeType: 3, data: original, parentElement: paragraph };
    const document = {
        nodeType: 9,
        body: { get innerText() { return text.data; } },
        defaultView: { getComputedStyle: () => style },
        createTreeWalker() {
            const nodes = [paragraph, text];
            if (opaqueTag) nodes.push({ ...paragraph, localName: opaqueTag, ownerDocument: document });
            return { nextNode: () => nodes.shift() };
        },
    };
    paragraph.ownerDocument = document;
    let timer;
    const context = vm.createContext({
        document,
        Node: { TEXT_NODE: 3 },
        NodeFilter: { SHOW_ELEMENT: 1, SHOW_TEXT: 4 },
        setTimeout: callback => { timer = callback; },
    });
    const patterns = [["[email]", "fixture@example[.]test", false]];
    const report = vm.runInContext(`${script.trim()}(${JSON.stringify(patterns)}, "restoreFixture")`, context);
    return { report, text, original, restore: () => timer?.() };
}

test("redacts the same node observed by capture and restores it afterwards", () => {
    const { report, text, original, restore } = fixture();
    assert.equal(report.ok, true);
    assert.equal(text.data, "[email] and ACS");
    assert.equal(report.expected.join(","), "[email]");
    assert.equal(report.originals.join(","), original.split(" ")[0]);
    assert.match(report.text, /\[email\] and ACS/);
    assert.doesNotMatch(report.text, /fixture@example\.test/);
    restore();
    assert.equal(text.data, original);
    text.data = "[email] and ACS";
    restore();
    assert.equal(text.data, "[email] and ACS");
});

test("refuses opaque content before modifying any text", () => {
    const { report, text, original } = fixture("canvas");
    assert.equal(report.ok, false);
    assert.equal(text.data, original);
});


test("refuses an inaccessible frame", () => {
    const { report, text, original } = fixture("iframe");
    assert.equal(report.ok, false);
    assert.equal(text.data, original);
});
