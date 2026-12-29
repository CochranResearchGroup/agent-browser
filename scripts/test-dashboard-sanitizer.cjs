const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const { chromium } = require('playwright');
const { buildWorkspaceViewportFixture } = require('./lib/workspace-viewport-browser-fixture.cjs');

const editorUrl = 'https://sanitizer-editor.test/sanitizer/dashboard/' + 'a'.repeat(64) + '/editor';
const aliceSelection = {
  browserId: 'alice-browser', tabId: 'alice', sessionId: 'alice-session',
  targetId: 'target-alice', profileId: 'shared-profile',
};

async function main() {
  const root = path.resolve(__dirname, '..');
  const artifacts = fs.mkdtempSync(path.join(os.tmpdir(), 'dashboard-sanitizer-'));
  const server = http.createServer((request, response) => {
    if (request.url === '/bundle.js') {
      response.setHeader('Content-Type', 'application/javascript; charset=utf-8');
      return response.end(fs.readFileSync(path.join(artifacts, 'bundle.js')));
    }
    response.setHeader('Content-Type', 'text/html; charset=utf-8');
    response.end('<div id="root"></div><script src="/bundle.js"></script>');
  });
  const closeServer = () => new Promise(resolve => server.close(resolve));
  let browser;
  try {
    await buildWorkspaceViewportFixture(root, path.join(root, 'scripts/fixtures/compact-native-workspace.tsx'), artifacts);
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const origin = `http://127.0.0.1:${server.address().port}`;
    browser = await chromium.launch({
      executablePath: process.env.AGENT_BROWSER_TEST_CHROME || '/usr/bin/google-chrome',
    });
    const context = await browser.newContext({ timezoneId: 'UTC' });
    const page = await context.newPage();
    page.setDefaultTimeout(7000);
    const pageErrors = [];
    page.on('pageerror', error => pageErrors.push(error.message));
    const requests = [];
    const statuses = {
      alice: { enabled: true, connected: true, protection: 'On', lastDelivery: 10.5, editorUrl, selection: aliceSelection },
      bob: { enabled: true, connected: false, protection: 'Unavailable · Blocked', lastDelivery: null },
    };
    let aliceHold;
    let aliceFailures = 0;
    await page.route('**/api/operator/sanitizer/status?*', async route => {
      const request = route.request();
      const url = new URL(request.url());
      const tab = url.searchParams.get('tabId');
      requests.push([request.method(), url.origin, [...url.searchParams.entries()]]);
      const status = statuses[tab];
      if (tab === 'alice' && aliceFailures > 0) {
        aliceFailures--;
        return route.fulfill({ status: 503, json: { error: 'SYNTHETIC-PRIVATE' } });
      }
      if (tab === 'alice' && aliceHold) {
        await aliceHold;
      }
      await route.fulfill(status
        ? { json: { ...status, diagnostic: 'SYNTHETIC-PRIVATE' },
            headers: { 'cache-control': 'no-store' } }
        : { status: 403, json: { error: 'SYNTHETIC-PRIVATE' } });
    });
    // Intercept the cross-origin navigation locally. Do not contact the hosted service.
    const opened = [];
    await context.route(editorUrl, route => {
      opened.push({ url: route.request().url(), referer: route.request().headers().referer });
      return route.fulfill({ contentType: 'text/html; charset=utf-8', body: '<h1>Shared editor fixture</h1>' });
    });

    const status = page.getByRole('dialog', { name: 'Sanitizer' });
    const editor = status.getByRole('link', { name: 'Open Sanitizer editor' });
    const switchSelection = tab => page.evaluate(tabId => {
      const next = new URL(location.href);
      next.searchParams.set('browser', 'alice-browser');
      next.searchParams.set('tab', tabId);
      next.searchParams.set('session', tabId + '-session');
      history.replaceState(null, '', next.href);
      dispatchEvent(new CustomEvent('agent-browser-dashboard-workspace-selection-change'));
    }, tab);
    await page.goto(`${origin}/?browser=alice-browser&tab=alice&session=alice-session`);
    // The status now lives in the panel opened from the persistent toolbar shield.
    await page.getByRole('button', { name: 'Sanitizer: Protected', exact: true }).click();
    await status.getByText('Protected', { exact: true }).waitFor();
    await status.getByText('Connected', { exact: true }).waitFor();
    assert.equal(await status.locator('time').getAttribute('datetime'), '1970-01-01T00:00:10.500Z');
    assert.deepEqual(requests.find(([, , query]) => query.some(([key]) => key === 'tabId')), ['GET', origin, [['browserId', 'alice-browser'], ['tabId', 'alice']]]);
    assert.equal(await editor.getAttribute('href'), editorUrl);
    assert.equal(await editor.getAttribute('rel'), 'noopener noreferrer');
    const popupPromise = page.waitForEvent('popup');
    await editor.click();
    const popup = await popupPromise;
    await popup.getByRole('heading', { name: 'Shared editor fixture' }).waitFor();
    assert.deepEqual(opened, [{ url: editorUrl, referer: undefined }]);
    assert.equal(await popup.evaluate(() => window.opener), null);
    await popup.close();

    statuses.alice.selection = { ...aliceSelection, profileId: 'unbound-profile' };
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await status.getByText('Unknown or unconfigured', { exact: true }).waitFor();
    assert.equal(await editor.count(), 0);
    assert.equal(await status.locator('time').count(), 0);
    statuses.alice.selection = aliceSelection;
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await status.getByText('Protected', { exact: true }).waitFor();

    // A focused tab recovers after temporary transport failures without relying on focus changes.
    aliceFailures = 2;
    statuses.alice.lastDelivery = 11.5;
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await status.getByText('Status unavailable', { exact: true }).waitFor();
    assert.equal(await editor.count(), 0);
    assert.equal(await status.locator('time').count(), 0);
    await status.getByRole('button', { name: 'Retry status' }).waitFor();
    await status.getByText('Protected', { exact: true }).waitFor();
    assert.equal(aliceFailures, 0);
    assert.equal(await status.locator('time').getAttribute('datetime'), '1970-01-01T00:00:11.500Z');
    assert.equal(await editor.getAttribute('href'), editorUrl);

    // A late response for Alice cannot replace Bob's status or reveal Alice's delivery time.
    let release;
    const didHold = page.waitForRequest(request =>
      request.url().includes('/api/operator/sanitizer/status') && request.url().includes('tabId=alice'));
    aliceHold = new Promise(resolve => { release = resolve; });
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await didHold;
    await switchSelection('bob');
    try {
      await status.getByText('Outage blocked', { exact: true }).waitFor();
    } catch (error) {
      throw new Error(`Bob selection failed: ${JSON.stringify({ requests, pageErrors })}`, { cause: error });
    } finally {
      release();
      aliceHold = null;
    }
    await status.getByText('Disconnected', { exact: true }).waitFor();
    await status.getByText('None recorded', { exact: true }).waitFor();
    assert.equal(await status.locator('time').count(), 0);
    assert.equal(await editor.count(), 0);

    for (const [data, label] of [
      [{ enabled: true, connected: true, protection: 'Off' }, 'Optional edits off'],
      [{ enabled: true, connected: true, protection: 'Unavailable · Passing through' }, 'Processor passthrough authorized'],
      [{ enabled: false, connected: false, protection: null }, 'Integration disabled'],
    ]) {
      statuses.bob = { ...data, lastDelivery: null, editorUrl: 'javascript:alert(1)' };
      await page.evaluate(() => dispatchEvent(new Event('focus')));
      await status.getByText(label, { exact: true }).waitFor();
      assert.equal(await editor.count(), 0);
    }
    statuses.bob = { enabled: true, connected: false, protection: 'On', lastDelivery: null };
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await status.getByText('Status unavailable', { exact: true }).waitFor();
    assert.equal(await editor.count(), 0);
    delete statuses.bob;
    const denied = page.waitForResponse(response => response.url().includes('tabId=bob') && response.status() === 403);
    await page.evaluate(() => dispatchEvent(new Event('focus')));
    await denied;
    await status.getByText('Unknown or unconfigured', { exact: true }).waitFor();
    assert.equal(await editor.count(), 0);
    assert.equal(await page.getByText(/SYNTHETIC-PRIVATE/).count(), 0);
    console.log('Dashboard shows five protection states, separate connection and delivery, trusted editor link, and closed absent or stale status.');
  } finally {
    await browser?.close();
    await closeServer();
    fs.rmSync(artifacts, { recursive: true, force: true });
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
