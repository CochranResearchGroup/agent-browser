import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium } from 'playwright';
import { readIsuIlliadMainMenu } from './verify-isu-illiad.mjs';

const portal = 'https://iastate.illiad.oclc.org/illiad/';
const microsoft = 'https://login.microsoftonline.com/';
const account = 'synthetic-netid@iastate.edu';
const serviceTabHandle = {
  browserId: 'session:isu-fixture',
  sessionName: 'isu-fixture',
  tabId: 'target:target-1',
  targetId: 'target-1',
  profileId: 'isu-fixture',
  leaseId: 'isu-fixture',
  valid: true,
};

function menu({ netId = 'synthetic-netid', expanded = true, hasMainMenu = true } = {}) {
  return `<nav><ul>
    <li>${hasMainMenu ? '<a href="illiad.dll?Action=10&Form=10">Main Menu</a>' : ''}</li>
    <li><a href="illiad.dll?Action=99">Logoff</a></li>
    <li>
      <a href="#" aria-expanded="${expanded}">Profile</a>
      <ul ${expanded ? '' : 'hidden'}>
        <li><a href="illiad.dll?Action=10&Form=81">Update Profile</a></li>
        <li>Logged in as ${netId}</li>
      </ul>
    </li>
  </ul></nav><main><h1>ILLiad</h1><p>Example patron data that must stay private.</p></main>`;
}

async function fixture(run) {
  const browser = await chromium.launch({
    executablePath: process.env.AGENT_BROWSER_ISU_FIXTURE_CHROME ?? '/usr/bin/google-chrome',
  });
  try {
    const page = await browser.newPage();
    let html = menu();
    let requests = 0;
    let wrongTarget = false;
    await page.route('**/*', route => {
      assert.equal(route.request().method(), 'GET');
      return route.fulfill({ contentType: 'text/html', body: html });
    });
    const read = expectedAccount => readIsuIlliadMainMenu({
      baseUrl: 'http://127.0.0.1:4849',
      serviceName: 'isu-fixture',
      agentName: 'test-agent',
      taskName: 'verify-campus-resource',
      serviceTabHandle,
      expectedAccount: expectedAccount ?? account,
      fetch: async (_, init) => {
        requests++;
        const body = JSON.parse(init.body);
        assert.equal(body.action, 'evaluate');
        assert.deepEqual(body.serviceTabHandle, serviceTabHandle);
        return Response.json({ success: true, data: {
          action: 'evaluate', ok: true, resultTruncated: false,
          targetId: wrongTarget ? 'target-2' : serviceTabHandle.targetId,
          tabId: serviceTabHandle.tabId, profileId: serviceTabHandle.profileId,
          url: page.url(), result: await page.evaluate(body.script),
        } });
      },
    });
    await run({
      read, requests: () => requests,
      foreignTarget: () => { wrongTarget = true; },
      load: async (url, document) => { html = document; await page.goto(url); },
    });
  } finally {
    await browser.close();
  }
}

test('independently verifies the Iowa State host, campus account and ILLiad Main Menu', () =>
  fixture(async f => {
    await f.load(portal, menu());
    const result = await f.read();
    assert.equal(result.outcome, 'verified');
    assert.deepEqual(result.checks, { institution: true, account: true, resource: true });
    assert.doesNotMatch(JSON.stringify(result), /synthetic-netid|Example patron data/);
    assert.equal(f.requests(), 1);
  }));

test('accepts ILLiad profile link wording changes with the independently known destination', () =>
  fixture(async f => {
    await f.load(portal, menu().replace('Update Profile', 'Edit personal information'));
    assert.equal((await f.read()).outcome, 'verified');
  }));

test('a provider screen cannot finish the read and continuation reuses the same lease', () =>
  fixture(async f => {
    await f.load(microsoft, '<h1>Verify your identity</h1><button>Verify</button>');
    assert.equal((await f.read()).outcome, 'application_return_pending');
    assert.equal(f.requests(), 1);
    await f.load(portal, menu({ expanded: false }));
    assert.deepEqual((await f.read()).checks, { institution: true, account: false, resource: true });
    await f.load(portal, menu());
    assert.equal((await f.read()).outcome, 'verified');
    assert.equal(f.requests(), 3);
  }));

test('wrong institutions, wrong or ambiguous accounts, and missing resources stop independently', () =>
  fixture(async f => {
    assert.equal((await f.read('synthetic-netid@outlook.com')).outcome, 'invalid_binding');
    assert.equal(f.requests(), 0);
    for (const url of ['https://login.live.com/', 'https://unrelated.illiad.oclc.org/illiad/']) {
      await f.load(url, menu());
      assert.deepEqual(await f.read(), {
        outcome: 'access_unverified', checks: { institution: false, account: false, resource: false },
      });
    }
    await f.load(portal, menu({ netId: 'different-netid' }));
    assert.deepEqual(await f.read(), {
      outcome: 'account_mismatch', checks: { institution: true, account: false, resource: true },
    });
    await f.load(portal, menu({ netId: 'synthetic-netid</li><li>Logged in as another-netid' }));
    assert.equal((await f.read()).checks.account, false);
    await f.load(portal, menu({ hasMainMenu: false }));
    assert.deepEqual(await f.read(), {
      outcome: 'access_unverified', checks: { institution: true, account: true, resource: false },
    });
    await f.load(portal, menu());
    f.foreignTarget();
    assert.equal((await f.read()).outcome, 'observation_unavailable');
  }));
