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
  page.setDefaultNavigationTimeout(20000);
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
  const tooltip = page.getByRole("tooltip");
  assert.equal(await shield.innerText(), "No tab");
  assert.equal(await shield.locator("svg.lucide-shield").getAttribute("aria-hidden"), "true");
  assert.equal(await shield.getAttribute("data-tone"), "unknown");
  assert.equal(await tooltip.textContent(), "Select a live managed tab to see its effective protection.");
  assert.equal(await shield.getAttribute("aria-describedby"), await tooltip.getAttribute("id"));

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
  assert.equal(await tooltip.textContent(), "Select a live managed tab to see its effective protection.");
  await page.keyboard.press("Space");
  const overview = dialog.getByRole("tab", { name: "Overview", exact: true, selected: true });
  await overview.focus();
  const tabs = dialog.getByRole("tablist", { name: "Sanitizer sections" });
  const sections = ["Protection settings", "Profiles and applications", "Rules and lists", "Diagnostics and previews"];
  assert.deepEqual(await tabs.getByRole("tab").allTextContents(), ["Overview", ...sections]);
  for (const name of sections) {
    await page.keyboard.press("ArrowRight");
    await dialog.getByRole("tabpanel", { name, exact: true }).waitFor();
  }
});

const tabUrl = tab => `/?browser=alice-browser&tab=${tab}&session=${tab}-session`;
const contextualOrigin = "https://sanitizer-editor.test/sanitizer/dashboard/" + "a".repeat(64);
const editor = contextualOrigin + "/editor";
const preview = contextualOrigin + "/diagnostics";
const aliceSelection = {
  browserId: "alice-browser", tabId: "alice", sessionId: "alice-session",
  targetId: "target-alice", profileId: "shared-profile",
};

function reply(route, status, data = {}) {
  return route.fulfill({ status, json: data, headers: { "cache-control": "no-store" } });
}

async function assertIndicator(page, { label, short, icon, tone, detail }) {
  const shield = page.getByRole("button", { name: `Sanitizer: ${label}`, exact: true });
  assert.equal(await shield.innerText(), short);
  assert.equal(await shield.getAttribute("data-tone"), tone);
  assert.equal(await shield.locator(`svg.lucide-${icon}`).getAttribute("aria-hidden"), "true");
  await shield.hover();
  assert.equal(await page.getByRole("tooltip").textContent(), detail);
  return shield;
}

test("the shield describes authenticated tab protection independently of connection and delivery", async t => {
  let current;
  let serviceUnavailable = false;
  const page = await workspace(t, {
    status: (route, url) => url.searchParams.has("tabId") && serviceUnavailable
      ? reply(route, 503)
      : current ? reply(route, 200, current) : reply(route, 404),
  });
  const cases = [
    ["Protected", "Active", "shield-check", "active", "Sanitizer is protecting this tab’s agent observations.", "On", true],
    ["Optional edits off", "Reduced", "shield-alert", "reduced", "Mandatory protection remains active with optional transformations disabled.", "Off", true],
    ["Processor passthrough authorized", "Passing", "shield-alert", "reduced", "Sanitizer’s owner has authorized passthrough during a processor outage.", "Unavailable · Passing through", true],
    ["Outage blocked", "Blocked", "shield-x", "blocked", "Protected agent observations are withheld during the outage.", "Unavailable · Blocked", true],
    ["Outage blocked", "Blocked", "shield-x", "blocked", "Protected agent observations are withheld during the outage.", "Unavailable · Blocked", false],
    ["Integration disabled", "Off", "shield-off", "disabled", "Agent Browser is operating with Sanitizer integration off.", null, false],
  ];
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: /^Sanitizer:/ }).waitFor();
  await page.getByRole("button", { name: "Collapse browser rail" }).click();
  for (const [label, short, icon, tone, detail, protection, connected] of cases) {
    current = { enabled: protection !== null, connected, protection, lastDelivery: connected ? 100 : null,
      editorUrl: editor, previewUrl: preview, selection: aliceSelection };
    const read = page.waitForResponse(response => new URL(response.url()).searchParams.get("tabId") === "alice");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    assert.deepEqual(await (await read).json(), current);
    const shield = await assertIndicator(page, { label, short, icon, tone, detail });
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
  serviceUnavailable = true;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await assertIndicator(page, {
    label: "Status unavailable", short: "Offline", icon: "shield-x", tone: "blocked",
    detail: "The dashboard could not confirm current protection.",
  });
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
      const delayed = hold;
      if (delayed) {
        started.resolve();
        await release.promise;
      }
      try {
        await reply(route, 200, { enabled: true, connected: true, protection: "On", lastDelivery: 100, editorUrl: editor, previewUrl: preview, selection: aliceSelection });
      } finally {
        if (delayed) answered.resolve();
      }
    },
  });
  t.after(() => release.resolve());
  await page.clock.install();
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: "Sanitizer: Protected", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  const editorLink = dialog.getByRole("link", { name: "Open Sanitizer editor" });
  const previewLink = dialog.getByRole("link", { name: "Open private previews" });
  assert.equal(await editorLink.getAttribute("href"), editor);
  assert.equal(await dialog.locator("time").getAttribute("datetime"), "1970-01-01T00:01:40.000Z");
  await dialog.getByRole("tab", { name: "Diagnostics and previews" }).click();
  assert.equal(await previewLink.getAttribute("href"), preview);
  await dialog.getByRole("tab", { name: "Overview" }).click();

  hold = true;
  await page.clock.fastForward(5000);
  await started.promise;
  assert.equal(await editorLink.getAttribute("href"), editor);
  await page.evaluate(url => {
    history.replaceState({}, "", url);
    window.dispatchEvent(new Event("agent-browser-dashboard-workspace-selection-change"));
  }, tabUrl("bob"));
  await dialog.getByText("Unknown or unconfigured", { exact: true }).waitFor();
  assert.equal(await editorLink.count(), 0);
  release.resolve();
  await answered.promise;
  assert.equal(await editorLink.count(), 0);
  assert.equal(await dialog.locator("time").count(), 0);
  await dialog.getByRole("tab", { name: "Rules and lists" }).click();
  assert.equal(await editorLink.count(), 0);
  await dialog.getByRole("tab", { name: "Diagnostics and previews" }).click();
  assert.equal(await previewLink.count(), 0);
});

test("an authenticated non-owner sees unknown tab status and no private links or controls", async t => {
  let owner = true;
  const status = { enabled: true, connected: true, protection: "On", lastDelivery: 100, editorUrl: editor, previewUrl: preview, selection: aliceSelection };
  const settings = { revision: 0, masterEnabled: true, globalEnabled: false, profiles: {} };
  const page = await workspace(t, {
    status: (route, url) => url.searchParams.has("tabId")
      ? reply(route, owner ? 200 : 404, owner ? status : {})
      : reply(route, 404),
    settings: route => reply(route, owner ? 200 : 404, owner ? settings : {}),
  });
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: "Sanitizer: Protected", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  const section = name => dialog.getByRole("tab", { name, exact: true });
  const editorLink = dialog.getByRole("link", { name: "Open Sanitizer editor" });
  const previewLink = dialog.getByRole("link", { name: "Open private previews" });
  const masterSwitch = dialog.getByRole("button", { name: "Turn master switch off" });
  assert.equal(await editorLink.getAttribute("href"), editor);
  await section("Diagnostics and previews").click();
  assert.equal(await previewLink.getAttribute("href"), preview);
  await section("Protection settings").click();
  await masterSwitch.waitFor();

  owner = false;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await dialog.getByText(/Settings unavailable/).waitFor();
  assert.equal(await masterSwitch.count(), 0);
  await section("Rules and lists").click();
  assert.equal(await editorLink.count(), 0);
  await section("Diagnostics and previews").click();
  assert.equal(await previewLink.count(), 0);
  await section("Overview").click();
  await dialog.getByText("Unknown or unconfigured", { exact: true }).waitFor();
  assert.equal(await dialog.locator("time").count(), 0);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await assertIndicator(page, {
    label: "Unknown or unconfigured", short: "Unknown", icon: "shield", tone: "unknown",
    detail: "The dashboard has no verified status for this tab.",
  });
});

test("returning to the dashboard clears private links until operator access is verified again", async t => {
  const requestStarted = Promise.withResolvers();
  const releaseDenial = Promise.withResolvers();
  let denied = false;
  const page = await workspace(t, {
    status: async (route, url) => {
      if (!url.searchParams.has("tabId")) return reply(route, 404);
      if (denied) {
        requestStarted.resolve();
        await releaseDenial.promise;
        return reply(route, 403);
      }
      return reply(route, 200, {
        enabled: true, connected: true, protection: "On", lastDelivery: 100, editorUrl: editor, previewUrl: preview, selection: aliceSelection,
      });
    },
  });
  t.after(() => releaseDenial.resolve());
  await page.goto("https://dashboard.test" + tabUrl("alice"));
  await page.getByRole("button", { name: "Sanitizer: Protected", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  await dialog.getByRole("tab", { name: "Diagnostics and previews" }).click();
  const previewLink = dialog.getByRole("link", { name: "Open private previews" });
  assert.equal(await previewLink.getAttribute("href"), preview);

  denied = true;
  await page.clock.install();
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await previewLink.waitFor({ state: "detached", timeout: 2000 });
  await requestStarted.promise;
  await dialog.getByRole("tab", { name: "Rules and lists" }).click();
  assert.equal(await dialog.getByRole("link", { name: "Open Sanitizer editor" }).count(), 0);
  const denial = page.waitForResponse(response => response.status() === 403);
  releaseDenial.resolve();
  await denial;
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
  const shield = await assertIndicator(page, {
    label: "Unconfigured", short: "Setup", icon: "shield", tone: "unknown",
    detail: "Configure a compatible shared Sanitizer service to enable protection.",
  });
  await shield.click();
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

test("the dashboard warns about a timed suspension while closed and filters its activity", async t => {
  const id = "0123456789abcdef0123456789abcdef";
  let suspended = true;
  const activity = [
    { revision: 1, id: null, operator: "owner", agent: null, scope: "profile",
      target: "profile", action: "settings:profile:enabled", source: "dashboard",
      outcome: "applied", expiresAt: null, restoredRevision: null },
    { revision: 2, id, operator: "owner", agent: "agent", scope: "global",
      target: null, action: "suspend-global", source: "codex",
      outcome: "active", expiresAt: 200, restoredRevision: null },
  ];
  const state = () => ({
    revision: suspended ? 2 : 4, masterEnabled: true, globalEnabled: true,
    globalSuspension: suspended ? { id, operator: "owner", agent: "agent", expiresAt: 200, remainingSeconds: 59 } : null,
    activity, standingOverrides: { profile: "inherit" },
    profiles: { profile: { configured: "enabled", effectiveEnabled: !suspended } },
    temporaryOverrides: [], temporaryOverridesClockQualified: true,
  });
  const page = await workspace(t, { settings: route => {
    if (route.request().method() === "POST") {
      assert.deepEqual(route.request().postDataJSON(), { setting: "master", value: "on", revision: 2 });
      suspended = false;
      activity[1] = { ...activity[1], outcome: "re-enabled", restoredRevision: 3 };
    }
    return reply(route, 200, state());
  } });
  await page.goto("https://dashboard.test/");
  const warning = page.getByRole("alert").filter({ hasText: "Sanitizer is suspended across Agent Browser" });
  await warning.waitFor();
  await warning.getByText("00:59", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Collapse browser rail" }).click();
  await warning.waitFor();
  await page.getByRole("button", { name: /^Sanitizer:/ }).click();
  const dialog = page.getByRole("dialog", { name: "Sanitizer" });
  await dialog.getByRole("tab", { name: "Protection settings" }).click();
  await dialog.getByText("Override and settings activity", { exact: true }).click();
  await dialog.getByLabel("Activity scope").selectOption("global");
  await dialog.getByText("Global suspension", { exact: true }).waitFor();
  assert.equal(await dialog.getByText("Profile preference", { exact: true }).count(), 0);
  await dialog.getByRole("button", { name: "Re-enable Sanitizer now" }).click();
  await dialog.getByRole("listitem").getByText("Re-enabled", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await warning.waitFor({ state: "detached" });
});
