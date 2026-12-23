const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const http = require('node:http');
const { chromium } = require('playwright');
const { buildWorkspaceViewportFixture } = require('./lib/workspace-viewport-browser-fixture.cjs');
(async () => {
  const root = path.resolve(__dirname, '..');
  const artifacts = fs.mkdtempSync(path.join(os.tmpdir(), 'workspace-startup-'));
  let server, browser, browserServer;
  const owned = new Map();
  const capture = () => {
    const rows = [];
    for (const name of fs.readdirSync("/proc")) {
      if (!/^\d+$/.test(name)) continue;
      try { const fields = fs.readFileSync(`/proc/${name}/stat`, "utf8").split(") ").at(-1).split(" "); rows.push({ pid: Number(name), parent: Number(fields[1]), start: fields[19] }); } catch {}
    }
    const ids = new Set([browserServer.process().pid]);
    for (let i = 0; i < rows.length; i++) for (const row of rows) if (ids.has(row.parent)) ids.add(row.pid);
    for (const row of rows) if (ids.has(row.pid)) owned.set(`${row.pid}:${row.start}`, row);
  };
  try {
    await buildWorkspaceViewportFixture(root, path.join(root, 'scripts/fixtures/workspace-startup.tsx'), artifacts);
    server = http.createServer((request, response) => {
      response.setHeader('Content-Type', request.url === '/bundle.js' ? 'application/javascript' : 'text/html');
      response.end(request.url === '/bundle.js' ? fs.readFileSync(path.join(artifacts, 'bundle.js')) : '<div id="root"></div><script src="/bundle.js"></script>');
    });
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    browserServer = await chromium.launchServer({ headless: true, executablePath: process.env.AGENT_BROWSER_TEST_CHROME || '/usr/bin/google-chrome' });
    browser = await chromium.connect(browserServer.wsEndpoint());
    for (const mode of ['transient', 'ready', 'unknown', 'manual', 'failed', 'empty']) {
      const context = await browser.newContext();
      try {
        const page = await context.newPage();
        const reads = [], revalidations = [], errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await page.route('**/api/**', async route => {
          if (!route.request().url().includes('/api/service/status')) return route.fulfill({ json: { success: true, data: {} } });
          reads.push(Date.now());
          revalidations.push(route.request().headers()["x-agent-browser-revalidate"] ?? null);
          if (mode === 'failed' || (mode === 'transient' && reads.length === 1)) return route.fulfill({ status: 503, json: { success: false } });
          const state = mode === 'manual' || (mode === 'ready' && reads.length >= 2) ? 'live' : 'unknown';
          const workspace = { schemaVersion: 'agent-browser.managed-workspace.v1', source: 'managed-owner', observedAtMs: Date.now(), observationAgeMs: 0,
            profiles: { p: { id: 'p', kind: 'disposable' } },
            browsers: { b: { id: 'b', profileId: 'p', pid: 42, presence: { state }, activeSessionIds: ['s'], state: 'reported' } },
            sessions: reads.length === 1 ? {} : { s: { id: 's', name: 'synthetic', profileId: 'p', browserId: 'b', createdAtMs: 1, lastActivityAtMs: 1, expiresAtMs: 0, currentTabId: 't' } },
            observedTabs: mode === 'manual' && reads.length === 1 ? {'observed:b:target':{id:'observed:b:target',targetId:'target',browserId:'b',title:'Synthetic task',url:'about:blank'}} : {},
            tabs: mode === 'empty' || (mode === 'manual' && reads.length === 1) ? {} : { t: { id: 't', targetId: 'target', browserId: 'b', sessionId: 's', createdAtMs: 1, presence: { state }, url: 'about:blank', title: 'Synthetic task' } } };
          return route.fulfill({ json: { success: true, data: { browserRuntime: { state: 'available', workspace } } } });
        });
        await page.goto(`http://127.0.0.1:${server.address().port}`);
        if (mode === 'transient') {
          await page.getByRole('button', { name: 'Synthetic task', exact: true }).waitFor({timeout: 2000});
          assert.equal(reads.length, 2);
        } else if (mode === 'ready' || mode === 'unknown' || mode === 'manual') {
          const row = page.getByRole('button', { name: 'Synthetic task', exact: true });
          await row.waitFor({ timeout: 2000 });
          assert.equal(reads.length, 1, 'first indexed snapshot lists the tab before session data');
          await row.click();
          const selected = new URL(page.url()).searchParams.get('tab');
          assert.ok(selected, 'an unlabeled tab remains selectable');
          await page.waitForTimeout(1800);
          assert.equal(reads.length, 1, 'unknown metadata must not trigger rapid catch-up reads');
          if (mode === 'manual') {
            assert.equal(await page.getByRole('button', {name:'Teach this site'}).isDisabled(), true, 'unowned targets must not offer managed actions');
          }
          await page.getByRole('button', {name:'Refresh browsers'}).click();
          await row.getByText('synthetic', {exact:true}).waitFor();
          assert.equal(await row.getAttribute('aria-current'), 'page', 'late labels preserve the selected physical target');
          assert.equal(await row.count(), 1);
          assert.equal(new URL(page.url()).searchParams.get('tab'), selected);
        } else {
          await page.waitForTimeout(1600);
          assert.equal(reads.length, mode === 'failed' ? 2 : 1);
          assert.equal(await page.locator('.native-workspace-tab').count(), 0);
        }
        capture();
        assert.deepEqual(errors, []);
        console.log(JSON.stringify({ mode, requests: reads.length, elapsedMs: reads.at(-1) - reads[0] }));
      } finally { await context.close(); }
    }
  } finally {
    if (browserServer) capture();
    await browser?.close();
    await browserServer?.close();
    if (server) await new Promise(resolve => server.close(resolve));
    const remaining = () => [...owned.values()].filter(row => {
      try {
        const stat = fs.readFileSync(`/proc/${row.pid}/stat`, 'utf8').split(') ').at(-1).split(' ');
        return stat[0] !== 'Z' && stat[19] === row.start;
      } catch (error) {
        if (error.code === 'ENOENT') return false;
        throw error;
      }
    });
    for (let attempt = 0; attempt < 20 && remaining().length; attempt++) {
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    assert.deepEqual(remaining(), [], 'owned fixture browser generations must exit after close');
    console.log(JSON.stringify({ observedProcessGenerations: owned.size, retained: 0 }));
    fs.rmSync(artifacts, { recursive: true, force: true });
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
