const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { test, after, before } = require("node:test");
const { chromium } = require("playwright");
const { buildWorkspaceViewportFixture } = require("./lib/workspace-viewport-browser-fixture.cjs");

let browser;
let artifacts;
let bundle;
let css;

before(async () => {
  const root = path.resolve(__dirname, "..");
  artifacts = fs.mkdtempSync(path.join(process.env.DASHBOARD_TEST_ARTIFACTS || os.tmpdir(), "sanitizer-shield-"));
  await buildWorkspaceViewportFixture(root, path.join(__dirname, "fixtures/compact-native-workspace.tsx"), artifacts);
  bundle = fs.readFileSync(path.join(artifacts, "bundle.js"));
  css = "body { margin: 0; } button { font: inherit; color: inherit; border: 0; background: transparent; } " +
    fs.readFileSync(path.join(root, "packages/dashboard/src/app/globals.css"), "utf8")
      .split("/* Native workspace keeps navigation compact and the desktop unobstructed. */")[1];
  browser = await chromium.launch({
    executablePath: process.env.AGENT_BROWSER_TEST_CHROME || "/usr/bin/google-chrome",
    headless: true,
  });
});

after(async () => {
  await browser?.close();
  if (artifacts) fs.rmSync(artifacts, { recursive: true });
});

async function workspace(t, { viewport, status, settings } = {}) {
  const page = await browser.newPage({ viewport, timezoneId: "UTC" });
  t.after(() => page.close());
  page.setDefaultTimeout(6000);
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== "https://dashboard.test") return route.abort();
    if (url.pathname === "/") return route.fulfill({
      contentType: "text/html; charset=utf-8",
      body: '<link rel="stylesheet" href="/native.css"><div id="root"></div><script src="/bundle.js"></script>',
    });
    if (url.pathname === "/native.css") return route.fulfill({ contentType: "text/css", body: css });
    if (url.pathname === "/bundle.js") return route.fulfill({ contentType: "application/javascript; charset=utf-8", body: bundle });
    if (url.pathname === "/api/operator/sanitizer/status" && status) return status(route, url);
    if (url.pathname === "/api/operator/sanitizer/settings" && settings) return settings(route);
    return route.fulfill({ status: 404, json: {} });
  });
  return page;
}

test("keyboard opens the persistent shield beside SiteGuides at either rail width", async t => {
  const page = await workspace(t, { viewport: { width: 360, height: 640 } });
  await page.goto("https://dashboard.test/");
  const shield = page.getByRole("button", { name: /^Sanitizer: No tab selected$/ });
  const guides = page.getByRole("button", { name: "SiteGuides", exact: true });
  await guides.focus();
  await page.keyboard.press("Tab");
  assert.equal(await shield.evaluate(element => element === document.activeElement), true);

  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  await page.keyboard.press("Enter");
  await dialog.getByText("Select a live managed tab to see its effective protection.").waitFor();
  const bounds = await dialog.boundingBox();
  assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 360);

  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(await shield.evaluate(element => element === document.activeElement), true);
  await page.getByRole("button", { name: "Collapse browser rail" }).click();
  await shield.focus();
  await page.keyboard.press("Space");
  const overview = dialog.getByRole("tab", { name: "Overview", exact: true, selected: true });
  await overview.focus();
  await page.keyboard.press("ArrowRight");
  await dialog.getByRole("tabpanel", { name: "Protection settings" }).waitFor();
  const tabs = dialog.getByRole("tablist", { name: "Sanitizer sections" });
  assert.deepEqual(await tabs.getByRole("tab").allTextContents(), [
    "Overview", "Protection settings", "Profiles and applications", "Rules and lists", "Diagnostics and previews",
  ]);
});

const tabUrl = tab => `/?browser=alice-browser&tab=${tab}&session=${tab}-session`;
const editor = "https://sanitizer-editor.test/editor";

function reply(route, status, data = {}) {
  return route.fulfill({ status, json: data, headers: { "cache-control": "no-store" } });
}

test("the shield describes authenticated tab protection independently of connection and delivery", async t => {
  let current;
  const page = await workspace(t, {
    status: route => current ? reply(route, 200, current) : reply(route, 404),
  });
  const cases = [
    ["Protected", "Active", "On", true],
    ["Optional edits off", "Reduced", "Off", true],
    ["Processor passthrough authorized", "Passing", "Unavailable · Passing through", true],
    ["Outage blocked", "Blocked", "Unavailable · Blocked", true],
    ["Outage blocked", "Blocked", "Unavailable · Blocked", false],
    ["Integration disabled", "Off", null, false],
  ];
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: /^Sanitizer:/ }).waitFor();
  for (const [label, short, protection, connected] of cases) {
    current = { enabled: protection !== null, connected, protection, lastDelivery: connected ? 100 : null,
      editorUrl: editor, previewUrl: "https://sanitizer-editor.test/sanitizer/diagnostics" };
    const read = page.waitForResponse(response => new URL(response.url()).searchParams.get("tabId") === "alice");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    assert.deepEqual(await (await read).json(), current);
    const shield = page.getByRole("button", { name: `Sanitizer: ${label}`, exact: true });
    const title = await shield.getAttribute("title");
    assert.ok(title.startsWith(`Sanitizer: ${label}`));
    assert.equal(await shield.innerText(), short);
    assert.equal(await shield.locator("svg").count(), 1);
    await shield.click();
    const dialog = page.getByRole("dialog", { name: "Sanitizer" });
    await dialog.getByText(connected ? "Connected" : "Disconnected", { exact: true }).waitFor();
    if (connected) assert.equal(await dialog.locator("time").getAttribute("datetime"), "1970-01-01T00:01:40.000Z");
    else await dialog.getByText("None recorded", { exact: true }).waitFor();
    if (!connected && current.enabled) {
      await dialog.getByRole("alert").getByText(/Sanitizer is disconnected/).waitFor();
      assert.equal(await dialog.getByRole("link", { name: "Open Sanitizer editor" }).count(), 0);
      await dialog.getByRole("tab", { name: "Diagnostics and previews" }).click();
      assert.equal(await dialog.getByRole("link", { name: "Open private previews" }).count(), 0);
      await dialog.getByRole("tab", { name: "Overview" }).click();
    } else {
      assert.equal(await dialog.getByRole("alert").count(), 0);
    }
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "hidden" });
  }
});

test("changing selection invalidates a bound editor link before a delayed reply can restore it", async t => {
  let hold = false;
  const started = Promise.withResolvers();
  const release = Promise.withResolvers();
  const answered = Promise.withResolvers();
  const page = await workspace(t, {
    status: async (route, url) => {
      if (url.searchParams.get("tabId") !== "alice") {
        return reply(route, 404, { editorUrl: "https://never-render.test/editor" });
      }
      if (hold) {
        started.resolve();
        await release.promise;
      }
      try {
        await reply(route, 200, { enabled: true, connected: true, protection: "On", lastDelivery: null, editorUrl: editor });
      } finally {
        if (hold) answered.resolve();
      }
    },
  });
  t.after(() => release.resolve());
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: "Sanitizer: Protected", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  const editorLink = dialog.getByRole("link", { name: "Open Sanitizer editor" });
  assert.equal(await editorLink.getAttribute("href"), editor);

  hold = true;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await started.promise;
  await page.evaluate(url => {
    history.replaceState({}, "", url);
    window.dispatchEvent(new Event("agent-browser-dashboard-workspace-selection-change"));
  }, tabUrl("bob"));
  await dialog.getByText("Unknown or unconfigured", { exact: true }).waitFor();
  assert.equal(await editorLink.count(), 0);
  release.resolve();
  await answered.promise;
  assert.equal(await editorLink.count(), 0);
  await dialog.getByRole("tab", { name: "Rules and lists" }).click();
  assert.equal(await editorLink.count(), 0);
});

test("setup diagnostics are available without a selected tab and stay separate from effective protection", async t => {
  const setup = {
    integrationEnabled: false, installation: "unconfigured", registration: "unregistered",
    connectivity: "unknown", lastProtectedDelivery: null, guidance: "PRIVATE-UPSTREAM-TEXT",
  };
  const page = await workspace(t, {
    status: (route, url) => url.searchParams.get("action") === "setup" ? reply(route, 200, setup) : reply(route, 404),
    settings: route => reply(route, 200, { revision: 0, masterEnabled: true, globalEnabled: false, profiles: {} }),
  });
  await page.goto("https://dashboard.test/");
  await page.getByRole("button", { name: "Sanitizer: Unconfigured", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  await dialog.getByText("Select a live managed tab to see its effective protection.").waitFor();
  await dialog.getByRole("tab", { name: "Diagnostics and previews" }).click();
  const diagnostics = dialog.getByRole("tabpanel", { name: "Diagnostics and previews" });
  for (const text of ["Unconfigured", "Unregistered", "Unknown", "None recorded"]) {
    await diagnostics.getByText(text, { exact: true }).waitFor();
  }
  assert.equal(await dialog.getByText("PRIVATE-UPSTREAM-TEXT").count(), 0);
  await dialog.getByRole("tab", { name: "Protection settings" }).click();
  await dialog.getByText("Disabled", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  setup.installation = "compatible";
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.getByRole("button", { name: "Sanitizer: Integration disabled", exact: true }).waitFor();
});
