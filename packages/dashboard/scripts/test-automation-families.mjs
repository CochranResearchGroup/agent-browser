import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright';

const build = resolve(process.argv[2] ?? 'packages/dashboard/out');
const skill = resolve('skills/agent-browser');
const workspace = await mkdtemp(join(tmpdir(), 'automation-families-test-'));
const settingsPath = join(workspace, 'preferences.json');
const catalogPath = join(workspace, 'catalog.json');
const applicationId = 'poster-studio';
const fixture = JSON.parse(await readFile(join(skill, 'templates/automation-family.synthetic.json'), 'utf8'));
fixture.identities.push({ id: 'archived', applicationId, label: 'Archived workspace', ref: 'fixture:identities/archived' });
fixture.capabilities[0].identityIds.push('archived');
fixture.methods.push({ ...fixture.methods[0], id: 'alternate-browser', ref: 'fixture:methods/alternate' });
fixture.capabilities[0].methodIds.push('alternate-browser');
fixture.readiness[0].state = 'tested';
fixture.readiness.push({ ...fixture.readiness[0], methodId: 'alternate-browser' });
const assessment = {
  schemaVersion: 1, evidenceScope: 'synthetic', applicationId, capabilityId: 'find-design', identityId: 'team',
  methods: fixture.methods.map(({ id }) => ({
    methodId: id, ref: 'fixture:assessment/' + id, experiences: ['browser'],
    availability: 'available', access: 'allowed', authorization: 'allowed',
    dataBoundary: 'allowed', constraints: 'satisfied',
    scores: { reliability: 4, fidelity: 4, cost: 4, time: 4, recoverability: 4 },
  })),
};
await writeFile(catalogPath, JSON.stringify(fixture));
const packet = { schemaVersion: 1, evidenceScope: 'synthetic',
  asOf: { earliestUtc: '2026-01-01T12:00:00Z', latestUtc: '2026-01-01T12:00:00Z' },
  targets: [{ applicationId, capabilityId: 'find-design', methodId: 'poster-browser',
    identityId: 'team', profileRef: 'fixture:profiles/team', workspaceRef: 'fixture:identities/team',
    revision: 'fixture:r1', dependencies: { guide: 'fixture:g1' }, baseline: 'blocked',
    baselineRef: 'fixture:evidence/blocked', significant: true, authorRef: 'fixture:author',
    assertionIds: ['workspace_verified'], maxAgeMs: 1000 }],
  observations: [] };
const server = createServer(async (request, response) => {
  const path = new URL(request.url, 'http://localhost').pathname;
  function json(value) {
    response.setHeader('content-type', 'application/json');
    response.end(JSON.stringify(value));
  }
  if (path === '/api/dashboard-auth/status') {
    return json({ authenticated: true, user: { username: 'fixture', role: 'operator', authenticationSource: 'ingress' } });
  }
  if (path === '/api/service/status') {
    return json({ success: true, data: { browserRuntime: { state: 'available', workspace: {
      schemaVersion: 'agent-browser.managed-workspace.v1', source: 'managed-owner',
      observedAtMs: Date.now(), browsers: {}, tabs: {}, sessions: {},
    } } } });
  }
  if (path === '/api/v1/desktops/browser-windows') {
    return json({ schemaVersion: 1, source: 'remote-view-native-windows', observedAtMs: Date.now(), desktops: [] });
  }
  if (path.startsWith('/api/')) return json({ success: false });
  try {
    const file = path === '/' ? 'index.html' : '.' + path;
    const bytes = await readFile(resolve(build, file));
    response.setHeader('content-type', path === '/' ? 'text/html' :
      path.endsWith('.js') ? 'application/javascript' : path.endsWith('.css') ? 'text/css' : 'application/octet-stream');
    response.end(bytes);
  } catch {
    response.writeHead(404);
    response.end();
  }
});
await new Promise(done => server.listen(0, '127.0.0.1', done));
const origin = 'http://127.0.0.1:' + server.address().port;
let browser;
try {
  browser = await chromium.launch({ channel: 'chrome' });
  const page = await browser.newPage({ viewport: { width: 430, height: 820 } });
  const outbound = [];
  page.on('request', request => {
    if (request.postData()) outbound.push(request.postData());
  });
  await page.route('**/*', route => route.request().url().startsWith(origin) ? route.continue() : route.abort());
  await page.exposeFunction('readFamilyTestFile', () => readFile(settingsPath, 'utf8'));
  await page.exposeFunction('writeFamilyTestFile', text => writeFile(settingsPath, text));
  await page.addInitScript(() => {
    window.showSaveFilePicker = async () => ({
      async createWritable() {
        let contents;
        return {
          async write(text) { contents = text; },
          async close() { await window.writeFamilyTestFile(contents); },
        };
      },
      async getFile() {
        return new File([await window.readFamilyTestFile()], 'preferences.json');
      },
    });
  });
  page.setDefaultTimeout(8000);
  await page.goto(origin);
  const openFamilies = async () => {
    await page.getByRole('button', { name: 'Profiles and SiteGuides' }).click();
    await page.getByRole('button', { name: 'Automation Families' }).click();
  };
  const upload = (name, payload) => page.getByLabel(name, { exact: true }).setInputFiles({
    name: 'fixture.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify(payload)),
  });
  await openFamilies();
  await page.getByText('Open a family catalog to inspect its routes.').waitFor();
  await page.getByLabel('Catalog files', { exact: true }).setInputFiles(catalogPath);
  await page.getByText('Design tools', { exact: true }).waitFor();
  await page.getByText('ambiguous_identity', { exact: true }).waitFor();
  await page.getByLabel('Describe a task').fill('Poster Studio find a design');
  await page.getByRole('button', { name: 'Discover routes' }).click();
  await page.getByText('Poster Studio · Find a design', { exact: true }).waitFor();
  await page.getByLabel('Describe a task').fill('missing application');
  await page.getByRole('button', { name: 'Discover routes' }).click();
  await page.getByText('no_match', { exact: true }).waitFor();
  await page.getByLabel('Describe a task').fill('Poster Studio find a design');
  await page.getByRole('button', { name: 'Discover routes' }).click();
  await page.getByLabel('Explicit identity').fill('archived');
  await page.getByText('identity_unavailable', { exact: true }).waitFor();
  await page.getByLabel('Explicit identity').clear();
  await page.getByText('Private evidence and preferences', { exact: true }).click();
  await upload('Readiness packet', packet);
  await page.getByText('team · poster-browser · blocked', { exact: true }).click();
  await page.getByText('fixture:evidence/blocked', { exact: true }).waitFor();
  await upload('Preference file', {
    schemaVersion: 1, scope: 'synthetic',
    applications: [{ applicationId, aliases: [{ name: 'Team alias', identityId: 'team' }],
      projects: [{ projectId: 'previous-project', identityId: 'archived' }] }],
    ignoredPrivateField: 'fixture:do-not-export',
  });
  await page.getByText('Preferences opened.', { exact: true }).waitFor();
  await page.getByLabel('Project ID').fill('previous-project');
  await page.getByText('identity_unavailable', { exact: true }).waitFor();
  await page.getByLabel('Explicit identity').fill('Team alias');
  await page.getByText('selected', { exact: true }).waitFor();
  await upload('Method assessment', assessment);
  await page.getByText('ambiguous_method', { exact: true }).waitFor();
  const restricted = { ...assessment, methods: assessment.methods.map(item => ({ ...item, availability: 'unavailable' })) };
  await upload('Method assessment', restricted);
  await page.getByText('no_eligible_method', { exact: true }).waitFor();
  await page.getByLabel('Project ID').clear();
  await page.getByLabel('Explicit identity').clear();
  await page.getByLabel('Preferred identity').selectOption('team');
  await page.getByRole('button', { name: 'Save preferences to file' }).click();
  await page.getByText('Preferences saved and read back.', { exact: true }).waitFor();
  const discover = JSON.parse(execFileSync(process.execPath, [join(skill, 'scripts/discover-family.mjs'),
    '--catalog', catalogPath, '--', 'Poster Studio find a design'], { encoding: 'utf8' }));
  const route = JSON.parse(execFileSync(process.execPath, [join(skill, 'scripts/route-identity.mjs'),
    '--settings', settingsPath], { encoding: 'utf8', input: JSON.stringify({ discovery: discover }) }));
  assert.equal(route.identity.id, 'team');
  assert.equal(route.source, 'preferred');
  const stored = await readFile(settingsPath, 'utf8');
  assert.doesNotMatch(stored, /do-not-export/);
  assert.deepEqual(JSON.parse(stored).applications[0].projects, [
    { projectId: 'previous-project', identityId: 'archived' },
  ]);
  await page.getByRole('button', { name: 'Close', exact: true }).click();
  await openFamilies();
  assert.equal(await page.getByLabel('Preferred identity').inputValue(), 'team');
  await page.reload();
  await openFamilies();
  await page.getByLabel('Catalog files', { exact: true }).setInputFiles(catalogPath);
  await page.getByText('Private evidence and preferences', { exact: true }).click();
  await page.getByLabel('Preference file', { exact: true }).setInputFiles(settingsPath);
  await page.getByText('selected', { exact: true }).waitFor();
  assert.equal(await page.getByLabel('Preferred identity').inputValue(), 'team');
  await upload('Preference file', { schemaVersion: 1, scope: 'local', applications: [] });
  await page.getByRole('alert').filter({ hasText: 'Preferences could not be imported' }).waitFor();
  assert.equal(await page.getByLabel('Preferred identity').inputValue(), 'team');
  const downloadPromise = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Download preferences' }).click();
  const downloaded = await downloadPromise;
  assert.deepEqual(JSON.parse(await readFile(await downloaded.path(), 'utf8')),
    JSON.parse(await readFile(settingsPath, 'utf8')));
  assert.doesNotMatch(outbound.join('\n'), /fixture:evidence\/blocked|Team alias|previous-project/);
  console.log('Mounted Automation Families preference, routing, scope, coverage and agent parity checks passed.');
} finally {
  await browser?.close();
  await new Promise(done => server.close(done));
  await rm(workspace, { force: true, recursive: true });
}
