import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const name = 'agent-browser-auth';
const family = JSON.parse(read('agent-surface.json')).families.find(f => f.trunk.name === name);
const branches = ['google', 'microsoft', 'saved-password', 'lastpass', 'auth-password', 'passkey',
  'second-factor', 'recover'].map(branch => 'sign-in/' + branch);
// Each skill points at Auth Receipts branches and keeps only what Agent Browser or gcloud-mcp owns.
const routes = {
  google: { guides: ['sign-in/google'], kept: ['gcloud-mcp', 'verify-google-cli-read.mjs', 'inspect_job'] },
  microsoft: {
    guides: ['sign-in/microsoft', 'sign-in/second-factor'],
    kept: ['Iowa State Outlook sign-in', 'isu-institutional-access.md'],
  },
  credentials: {
    guides: ['sign-in/saved-password', 'sign-in/lastpass', 'sign-in/auth-password', 'sign-in/passkey',
      'sign-in/recover'],
    kept: ['native_ready', 'asba-lastpass'],
  },
  mfa: { guides: ['sign-in/second-factor'], kept: [] },
};
const skill = suffix => read('skills/' + name + suffix + '/SKILL.md');
const named = text => [...new Set(text.match(/sign-in\/[a-z-]+/g))].sort();
const missing = text => text.split('## If the guide is missing\n')[1]?.split('copy of this skill.\n')[0];

test('Agent Browser reaches the authentication family and every Auth Receipts branch', () => {
  assert.ok(family);
  assert.ok(read('skills/agent-browser/SKILL.md').includes('/store/' + name + '/current/SKILL.md'));
  const guide = skill('');
  assert.deepEqual(named(guide), [...branches].sort());
  for (const term of ['auth-receipts skill', 'auth-receipts://skills/auth-receipts', 'browser_continue',
    'browser_control', 'native_ready', 'browser_handoff']) assert.ok(guide.includes(term), term);
  assert.equal(family.leaves.length, Object.keys(routes).length);
});

for (const [suffix, { guides, kept }] of Object.entries(routes)) {
  test('published route for ' + suffix, () => {
    const leaf = family?.leaves.find(item => item.name === name + '-' + suffix);
    assert.ok(leaf);
    const body = read(leaf.path + '/SKILL.md');
    assert.ok(body.includes('name: ' + leaf.name + '\n'));
    assert.match(body, /^disable-model-invocation: true$/m);
    assert.match(read(leaf.path + '/agents/openai.yaml'), /allow_implicit_invocation: false/);
    assert.deepEqual(named(body), [...guides].sort());
    assert.ok(body.includes('auth-receipts guide '));
    assert.ok(body.includes('auth-receipts://guides/'));
    for (const term of kept) assert.ok(body.includes(term), term);
  });
}

test('each skill gives the same repair when Auth Receipts is missing or out of date', () => {
  const expected = missing(skill(''));
  assert.match(expected.replace(/\s+/g, ' '), /missing or out of date.*repair is to install.*If you have no checkout, continue.*Do not use an older /);
  for (const suffix of Object.keys(routes)) assert.equal(missing(skill('-' + suffix)), expected, suffix);
  assert.match(read('skills/agent-browser/references/authentication.md').replace(/\s+/g, ' '),
    /missing or out of date on this machine\. Report that\. The repair is to install/);
});

test('number matching has one owner', () => {
  for (const suffix of ['', ...Object.keys(routes).map(route => '-' + route)]) {
    assert.doesNotMatch(skill(suffix), /every fresh prompt|displayed\s+number/i, suffix);
  }
});

const source = process.env.AUTH_RECEIPTS_SOURCE;
test('reviewed Auth Receipts source serves every named guide', { skip: !source && 'Set AUTH_RECEIPTS_SOURCE' }, () => {
  const run = (...args) => spawnSync(process.execPath, [join(source, 'bin/auth-receipts.mjs'), ...args], { encoding: 'utf8' });
  assert.match(run('skill').stdout, /^## Sign in to a site$/m);
  for (const branch of branches) {
    const result = run('guide', branch);
    assert.equal(result.status, 0, branch);
    assert.match(result.stdout, /^# /, branch);
  }
});
