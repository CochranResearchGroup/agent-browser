import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const name = 'agent-browser-auth';
const family = JSON.parse(read('agent-surface.json')).families.find(f => f.trunk.name === name);
const routes = {
  google: ['Google', 'callback', 'workspace'],
  microsoft: [
    'Work or school', 'Iowa State', 'Show more verification methods',
    "Request wasn't sent", 'sign-in timeout', 'pending approval', 'requesting application',
  ],
  credentials: ['native_ready', 'LastPass', 'ASBA', 'prepare_credential_login', 'auth_unavailable'],
  mfa: ['TOTP', 'Mail Receipts', 'gws', 'msgcli', 'IM Receipts', 'urgent_auth_watch'],
};

test('Agent Browser reaches the authentication family and its resume procedure', () => {
  assert.ok(family);
  assert.ok(read('skills/agent-browser/SKILL.md').includes('/store/' + name + '/current/SKILL.md'));
  const guide = read(family.trunk.path + '/SKILL.md');
  for (const term of ['original attempt', 'workspace', 'reconcile']) assert.ok(guide.includes(term), term);
  assert.equal(family.leaves.length, Object.keys(routes).length);
});

for (const [suffix, terms] of Object.entries(routes)) {
  test('published route for ' + suffix, () => {
    const leaf = family?.leaves.find(item => item.name === name + '-' + suffix);
    assert.ok(leaf);
    assert.ok(read(family.trunk.path + '/SKILL.md').includes('/store/' + leaf.name + '/current/SKILL.md'));
    const body = read(leaf.path + '/SKILL.md');
    assert.ok(body.includes('name: ' + leaf.name + '\n'));
    assert.match(body, /^disable-model-invocation: true$/m);
    assert.match(read(leaf.path + '/agents/openai.yaml'), /allow_implicit_invocation: false/);
    for (const term of terms) assert.ok(body.includes(term), term);
  });
}

test('Microsoft number-matching guidance calls for private relay and keeps one-time codes out of chat', () => {
  for (const suffix of ['', '-microsoft', '-mfa']) {
    const path = 'skills/' + name + suffix;
    const guide = read(path + '/SKILL.md').replace(/\s+/g, ' ');
    assert.match(guide, /number matching.*every fresh prompt/i, path);
    assert.match(guide, /immediately.*displayed number.*private chat/i, path);
    assert.match(guide, /never relay one-time codes/i, path);
  }
});
