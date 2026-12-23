import { test } from 'node:test';
import assert from 'node:assert/strict';
import { chromium } from 'playwright';
import { inspectCanvaAccess } from '../skills/agent-browser/scripts/canva-access.mjs';

const expected = { account: 'operator@example.test', team: 'Studio',
  title: 'Sample Cover', designId: 'Dtest01' };
const home = 'https://www.canva.com/';
const menu = '<div role="menu"><button role="menuitem">operator@example.test</button>' +
  '<button role="menuitem"><p>Studio</p><span aria-label="Number of team members">2</span></button></div>';
const read = page => page.evaluate(inspectCanvaAccess, expected);

async function fixture(t) {
  const browser = await chromium.launch({executablePath: process.env.AGENT_BROWSER_CANVA_FIXTURE_CHROME ?? '/usr/bin/google-chrome'});
  t.after(() => browser.close());
  const context = await browser.newContext({serviceWorkers:'block'});
  const visits = [];
  await context.route('**/*', route => {
    visits.push(route.request().url());
    return route.fulfill({contentType:'text/html', body: '<html><body></body></html>'});
  });
  const page = await context.newPage();
  await page.goto(home);
  return {page, visits};
}

test('Canva account menu distinguishes a sole team from a wrong or ambiguous workspace', async t => {
  const {page} = await fixture(t);
  await page.setContent(menu);
  assert.equal(await read(page), 'sole_team');
  await page.setContent(menu.replace('Studio', 'Other'));
  assert.equal(await read(page), 'workspace_mismatch');
  await page.setContent(menu.replace('operator@', 'another@'));
  assert.equal(await read(page), 'account_mismatch');
  await page.setContent(menu + menu);
  assert.equal(await read(page), 'identity_ambiguous');
});

const card = '<a href="/design/editor/shell?designId=Dtest01">Sample Cover</a>';
test('match one visible Canva design by title and canonical ID together', async t => {
  const {page} = await fixture(t);
  await page.setContent(card + card.replace('Sample Cover', 'Sample Cover copy'));
  assert.equal(await read(page), 'design_matched');
  await page.setContent(card.replace('Dtest01', 'Dtest02'));
  assert.equal(await read(page), 'design_mismatch');
  await page.setContent(card.replace('/design/', 'https://www.canva.com.example.test/design/'));
  assert.equal(await read(page), 'design_mismatch');
  await page.goto('https://www.canva.com.example.test/');
  await page.setContent(card);
  assert.equal(await read(page), 'origin_mismatch');
});

const provider = 'https://accounts.google.com/';
const callback = home + 'oauth/return';
test('only the original tab or its own popup can establish a Canva return', async t => {
  const {page, visits} = await fixture(t);
  const { inspectCanvaReturn } = await import('../skills/agent-browser/scripts/canva-access.mjs');
  const observe = returned => inspectCanvaReturn(page, returned);
  await page.goto(provider);
  assert.equal(await observe(page), 'provider_pending');
  await page.goto(callback);
  assert.equal(await observe(page), 'check_application');
  const peer = await page.context().newPage();
  await peer.goto(callback);
  assert.equal(await observe(peer), 'unowned_return');
  await page.goto(home + 'login');
  const opened = page.waitForEvent('popup');
  await page.evaluate(url => window.open(url), provider);
  const popup = await opened;
  await popup.goto('https://www.canva.com.example.test/');
  assert.equal(await observe(popup), 'origin_mismatch');
  await popup.goto(callback);
  assert.equal(await observe(popup), 'check_application');
  assert.equal(await read(page), 'unverified');
  const fresh = await page.context().newPage();
  await fresh.goto(home);
  await fresh.setContent(menu);
  assert.equal(await read(fresh), 'sole_team');
  assert.equal(page.url(), home + 'login');
  await page.close();
  assert.equal(await observe(popup), 'opener_closed');
  assert.equal(visits.filter(url => url === callback).length, 3);
});

test('an opener lost during an interrupted return cannot qualify the popup', async t => {
  const {page} = await fixture(t);
  const {inspectCanvaReturn} = await import('../skills/agent-browser/scripts/canva-access.mjs');
  const opened = page.waitForEvent('popup');
  await page.evaluate(url => window.open(url), provider);
  const popup = await opened;
  await popup.goto(callback);
  const returned = {
    isClosed: () => popup.isClosed(),
    url: () => popup.url(),
    async opener() {
      const original = await popup.opener();
      await page.close();
      return original;
    },
  };
  assert.equal(await inspectCanvaReturn(page, returned), 'opener_closed');
});
