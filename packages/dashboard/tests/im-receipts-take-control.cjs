const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const { chromium } = require('playwright');

const profiles = [
  { id: 'unrelated-profile', name: 'Unrelated' },
  { id: 'im-receipts-google-voice-personal-fixture', name: 'Personal Voice' },
  { id: 'im-receipts-google-voice-team-fixture', name: 'Team Voice' },
];
const viewer = 'https://viewer.example.test/view/fixture-control';
const library = process.argv.includes('--library');
const assetTypes = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.png': 'image/png' };

async function main() {
  const output = path.resolve(__dirname, '../out');
  const server = http.createServer(async (request, response) => {
    const pathname = new URL(request.url, 'http://127.0.0.1').pathname;
    const file = path.resolve(output, '.' + (pathname === '/browsers' ? '/browsers.html' : pathname));
    try {
      assert.ok(file.startsWith(output + path.sep));
      const contents = await fs.promises.readFile(file);
      response.setHeader('Content-Type', assetTypes[path.extname(file)] || 'application/octet-stream');
      response.end(contents);
    } catch {
      response.writeHead(404).end();
    }
  });

  let browser;
  let release = () => {};
  try {
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const origin = `http://127.0.0.1:${server.address().port}`;
    browser = await chromium.launch({
      executablePath: process.env.AGENT_BROWSER_TEST_CHROME || '/usr/bin/google-chrome',
      headless: true,
    });
    const page = await browser.newPage();
    page.setDefaultTimeout(6000);
    const requests = [];
    const launchRequests = [];
    const openRequests = [];
    const mistakes = [];
    let respond;
    await page.route('**/api/**', route => route.fulfill({ json: { success: true, data: {} } }));
    await page.route('**/api/dashboard-auth/status', route => route.fulfill({ json: {
      authenticated: true,
      user: { authenticationSource: 'ingress', username: 'fixture-user', role: 'user' },
    } }));
    await page.route('**/api/service/im-receipts/live-view', route => {
      openRequests.push(route.request().postDataJSON());
      return route.fulfill({ status: 409, json: {
        success: false, error: 'google_remote_view_owner_unverified',
      } });
    });
    await page.route('**/api/dashboard/browser-launch', route => {
      if (route.request().method() !== 'GET') {
        launchRequests.push(route.request().method());
        return route.fulfill({ status: 400, json: { success: false } });
      }
      return route.fulfill({ json: { success: true, data: {
        schemaVersion: 'agent-browser.workspace-browser-catalog.v1',
        builds: [{
          id: 'chrome-fixture', name: 'Fixture Chrome', family: 'chrome', version: '1',
          available: true, nativeBinary: true,
          selection: { expectedSha256: 'a'.repeat(64) },
        }],
        profiles: profiles.map(profile => ({
          ...profile, mode: 'cdp_free', family: 'chrome', version: '1',
          buildId: 'chrome-fixture', activeTaskCount: 0, canShareTabs: false,
        })),
      } } });
    });
    await page.route('**/api/dashboard/profile-library', route => route.fulfill({ json: {
      success: true, data: {
        profiles: profiles.map(profile => ({
          profile: { ...profile, siteAssociations: [] },
          currentUse: [],
          observedIdentity: { state: 'unknown', account: null },
          relevantSitePolicyIds: [],
        })),
        sitePolicies: [],
      },
    } }));
    await page.route('**/api/service/im-receipts/take-control', async route => {
      const request = route.request();
      requests.push({ method: request.method(), url: request.url(), body: request.postDataJSON() });
      if (!respond) {
        mistakes.push('unexpected control request');
        return route.abort();
      }
      return respond(route);
    });
    await page.route(viewer, route => route.fulfill({ body: '<main>Native fixture viewer</main>', contentType: 'text/html' }));
    await page.route('http://viewer.example.test/**', route => {
      mistakes.push('insecure viewer navigation');
      return route.abort();
    });

    await page.goto(origin + '/browsers');
    let profileChoice;
    let workspace;
    if (library) {
      await page.getByRole('main').getByRole('button', { name: 'Profiles and SiteGuides', exact: true }).click();
      workspace = page.getByRole('dialog', { name: 'Profiles and SiteGuides' });
      profileChoice = profile => workspace.getByRole('button', { name: profile.name, exact: true });
    } else {
      await page.getByRole('main').getByRole('button', { name: 'Open browser', exact: true }).click();
      workspace = page.getByRole('dialog', { name: 'Open browser' });
      await workspace.getByLabel('Profile kind').selectOption('existing');
      profileChoice = profile => workspace.getByRole('button', { name: 'Select ' + profile.name, exact: true });
    }
    const selectProfile = profile => profileChoice(profile).click();
    await selectProfile(profiles[0]);
    assert.equal(await workspace.getByRole('button', { name: 'Take control', exact: true }).count(), 0);
    await selectProfile(profiles[1]);
    const control = workspace.getByRole('button', { name: 'Take control', exact: true });
    await control.waitFor();
    assert.equal(requests.length, 0, 'selecting an enrolled profile does not transfer control');
    await workspace.getByRole('button', { name: 'Open browser', exact: true }).click();
    await workspace.getByRole('alert').filter({ hasText: 'Im Receipts could not verify the browser window' }).waitFor();
    assert.deepEqual(openRequests, [{ profileId: profiles[1].id }]);
    assert.equal(requests.length, 0, 'ordinary Open does not transfer control');

    const barrier = new Promise(resolve => { release = resolve; });
    respond = async route => {
      await barrier;
      return route.fulfill({ status: 409, json: {
        success: false, error: 'google_remote_view_control_profile_busy',
      } });
    };
    await control.click();
    const pending = workspace.getByRole('button', { name: 'Taking control…', exact: true });
    await pending.waitFor();
    assert.equal(await pending.isDisabled(), true);
    assert.equal(await workspace.getByRole('button', { name: 'Open browser', exact: true }).isDisabled(), true);
    assert.equal(await profileChoice(profiles[2]).isDisabled(), true);
    await pending.evaluate(button => button.click());
    release();
    await workspace.getByRole('alert').filter({ hasText: 'The selected profile is busy with another owner.' }).waitFor();
    assert.equal(requests.length, 1, 'a pending request cannot dispatch a duplicate');
    assert.deepEqual(requests[0].body.profileId, profiles[1].id);

    await selectProfile(profiles[2]);
    respond = route => route.fulfill({ json: { success: true, data: {
      url: 'http://viewer.example.test/view/fixture-control',
    } } });
    await control.click();
    await workspace.getByRole('alert').filter({ hasText: 'The Remote View address is invalid.' }).waitFor();
    assert.equal(new URL(page.url()).origin, origin);
    assert.deepEqual(requests[1].body.profileId, profiles[2].id);

    respond = route => route.fulfill({ json: { success: true, data: { url: viewer } } });
    await control.click();
    await page.waitForURL(viewer);
    await page.getByText('Native fixture viewer').waitFor();
    assert.equal(requests.length, 3);
    assert.deepEqual(requests[2].body.profileId, profiles[2].id);
    for (const request of requests) {
      assert.equal(request.method, 'POST');
      assert.equal(request.url, origin + '/api/service/im-receipts/take-control');
      assert.match(request.body.operationId, /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/);
    }
    assert.equal(new Set(requests.map(row => row.body.operationId)).size, requests.length);
    assert.deepEqual(launchRequests, [], 'Take control never dispatches the generic launch');
    assert.deepEqual(openRequests, [{ profileId: profiles[1].id }],
      'Take control never requests an ordinary view');
    assert.deepEqual(mistakes, []);
    console.log(`Verified exact Take control in ${library ? 'mounted profile library' : 'mounted toolbar dialog'} in the exported /browsers route`);
  } finally {
    release();
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
