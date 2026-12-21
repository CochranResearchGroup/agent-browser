import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const skill = fileURLToPath(new URL('../', import.meta.url));

function discover(t, request) {
  // Exercise the public discovery CLI with the base catalog's ID contract.
  const directory = mkdtempSync(join(tmpdir(), 'chatgpt-advanced-'));
  t.after(() => rmSync(directory, { recursive: true }));
  const catalog = join(directory, 'base.json');
  writeFileSync(catalog, JSON.stringify({
    schemaVersion: 1,
    scope: 'synthetic',
    families: [{ id: 'conversation', name: 'Conversation', ref: 'fixture:family' }],
    applications: [{
      id: 'chatgpt', name: 'ChatGPT', aliases: [], familyIds: ['conversation'], ref: 'fixture:app',
    }],
    identities: ['personal', 'team'].map((context) => ({
      id: `chatgpt.sample-${context}`, applicationId: 'chatgpt',
      label: `Sample ${context} workspace`, ref: `fixture:${context}`,
    })),
    methods: [{
      id: 'chatgpt.browser', applicationId: 'chatgpt', kind: 'browser',
      constraints: [], ref: 'fixture:browser',
    }],
  }));
  const result = spawnSync(process.execPath, [
    'scripts/discover-family.mjs', '--catalog', catalog,
    '--extension', 'templates/chatgpt-advanced.synthetic.json', '--', request,
  ], { cwd: skill, encoding: 'utf8' });
  assert.equal(result.status, 0, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

test('Settings fixture evidence stays scoped to the tested workspace and read-only goal', (t) => {
  const result = discover(t, 'View settings in ChatGPT');
  assert.equal(result.status, 'matched');
  assert.equal(result.evidenceScope, 'synthetic');
  assert.equal(result.nextAction, 'inspect_fixture');
  assert.equal(result.capability.id, 'chatgpt.settings-view');
  assert.equal(result.guides[0].ref, 'references/chatgpt-advanced.md');
  assert.deepEqual(result.identities.map(({ id }) => id), [
    'chatgpt.sample-personal', 'chatgpt.sample-team',
  ]);
  assert.deepEqual(result.readiness.map(({ identityId, methodId, state }) => ({
    identityId, methodId, state,
  })), [{
    identityId: 'chatgpt.sample-personal', methodId: 'chatgpt.browser', state: 'tested',
  }]);
});

test('Discovery distinguishes an unavailable admin route from untested advanced workflows', (t) => {
  const admin = discover(t, 'View workspace administration in ChatGPT');
  assert.equal(admin.status, 'matched');
  assert.deepEqual(admin.readiness.map(({ identityId, state }) => ({ identityId, state })), [
    { identityId: 'chatgpt.sample-personal', state: 'blocked' },
  ]);
  assert.match(admin.constraints.join(' '), /workspace admin role/i);

  for (const [phrase, capabilityId] of [
    ['run deep research', 'chatgpt.deep-research'],
    ['create a site', 'chatgpt.sites'],
    ['find Dot', 'chatgpt.dot'],
    ['inspect connectors', 'chatgpt.connectors'],
    ['generate an image', 'chatgpt.images'],
    ['inspect data controls', 'chatgpt.data-controls-view'],
  ]) {
    const result = discover(t, `${phrase} in ChatGPT`);
    assert.equal(result.status, 'matched', phrase);
    assert.equal(result.capability.id, capabilityId, phrase);
    assert.equal(result.evidenceScope, 'synthetic');
    assert.deepEqual(result.readiness, [], phrase);
  }
});
