import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const skill = new URL('../', import.meta.url);
const helper = fileURLToPath(new URL('scripts/discover-family.mjs', skill));
const fixture = fileURLToPath(new URL('templates/automation-family.synthetic.json', skill));

function discover(request, options = [], expectedExit = 0) {
  const result = spawnSync(process.execPath, [
    helper, '--catalog', fixture, ...options, '--', request,
  ], { encoding: 'utf8' });
  assert.equal(result.status, expectedExit, result.stderr);
  return JSON.parse(result.stdout);
}

test('a plain-language request returns linked options and synthetic readiness before launch', () => {
  const result = discover('Find a design in Poster Studio for our next meeting');
  assert.equal(result.status, 'matched');
  assert.equal(result.evidenceScope, 'synthetic');
  assert.deepEqual(result.application, {
    id: 'poster-studio', name: 'Poster Studio', ref: 'fixture:applications/poster-studio',
  });
  assert.equal(result.capability.id, 'find-design');
  assert.deepEqual(result.identities.map(({ profileRef }) => profileRef), ['fixture:profiles/team']);
  assert.deepEqual(result.methods.map(({ kind }) => kind), ['browser']);
  assert.deepEqual(result.constraints, ['Verify the receiving workspace before looking up a design.']);
  assert.equal(result.guides[0].ref, 'fixture:guides/poster-search');
  assert.deepEqual(result.readiness, [{
    identityId: 'team', methodId: 'poster-browser', state: 'documented',
    ref: 'fixture:evidence/poster-search',
  }]);
  assert.equal(result.nextAction, 'inspect_fixture');
});

function withExtension(context, catalog) {
  const dir = mkdtempSync(join(tmpdir(), 'family-discovery-'));
  context.after(() => rmSync(dir, { recursive: true }));
  const path = join(dir, 'extension.json');
  writeFileSync(path, JSON.stringify({ schemaVersion: 1, scope: 'synthetic', ...catalog }));
  return ['--extension', path];
}

test('an application extension round-trips two authoritative family memberships', (context) => {
  const options = withExtension(context, {
    applications: [{
      id: 'layout-desk', name: 'Layout Desk', aliases: ['Layout Desk'],
      familyIds: ['design', 'teamwork'], ref: 'fixture:applications/layout-desk',
    }],
    capabilities: [{
      id: 'inspect-layout', name: 'Inspect a layout', aliases: ['check a layout'],
      applicationId: 'layout-desk', ref: 'fixture:capabilities/inspect-layout',
      identityIds: [], methodIds: [], guideIds: [], constraints: [],
    }],
  });
  const result = discover('Could you check a layout in Layout Desk?', options);
  assert.equal(result.application.ref, 'fixture:applications/layout-desk');
  assert.equal(result.capability.id, 'inspect-layout');
  assert.deepEqual(result.families.map(({ ref }) => ref), [
    'fixture:families/design', 'fixture:families/teamwork',
  ]);
  assert.equal(discover('Find a design in Poster Studio', options).status, 'matched');
});

test('duplicate and missing references fail closed before matching', (context) => {
  const duplicate = withExtension(context, {
    families: [{ id: 'design', name: 'Duplicate', ref: 'fixture:families/duplicate' }],
  });
  const missing = withExtension(context, {
    applications: [{
      id: 'missing-family-app', name: 'Missing Family', aliases: [],
      familyIds: ['missing'], ref: 'fixture:applications/missing',
    }],
  });
  const crossApplication = withExtension(context, {
    applications: [{
      id: 'other-app', name: 'Other App', aliases: [],
      familyIds: ['design'], ref: 'fixture:applications/other',
    }],
    capabilities: [{
      id: 'cross-app', name: 'Look up design', aliases: [],
      applicationId: 'other-app', identityIds: ['team'], methodIds: [], guideIds: [],
      constraints: [], ref: 'fixture:capabilities/cross-app',
    }],
  });
  for (const options of [duplicate, missing, crossApplication]) {
    assert.deepEqual(discover('Find a design in Poster Studio', options, 2), {
      status: 'invalid_catalog', nextAction: 'review_catalog',
    });
  }
});

test('ambiguous discovery exposes options and stops before returning a route', (context) => {
  const options = withExtension(context, {
    capabilities: [{
      id: 'find-draft-design', name: 'Find a draft design', aliases: ['find a design'],
      applicationId: 'poster-studio', ref: 'fixture:capabilities/find-draft-design',
      identityIds: [], methodIds: [], guideIds: [], constraints: [],
    }],
  });
  assert.deepEqual(discover('Find a design in Poster Studio', options), {
    status: 'ambiguous_capability',
    evidenceScope: 'synthetic',
    application: { id: 'poster-studio', name: 'Poster Studio', ref: 'fixture:applications/poster-studio' },
    capabilities: [
      { id: 'find-design', name: 'Find a design', ref: 'fixture:capabilities/find-design' },
      { id: 'find-draft-design', name: 'Find a draft design', ref: 'fixture:capabilities/find-draft-design' },
    ],
    nextAction: 'clarify_capability',
  });
});

test('local discovery leaves workspace choice open and does not echo request or private extras', (context) => {
  const catalog = JSON.parse(readFileSync(fixture, 'utf8'));
  catalog.scope = 'local';
  catalog.identities.push({
    id: 'personal', applicationId: 'poster-studio', label: 'Personal workspace',
    profileRef: 'fixture:profiles/personal', ref: 'fixture:identities/personal',
    incidental: 'private-marker-from-catalog',
  });
  catalog.capabilities[0].identityIds.push('personal');
  const dir = mkdtempSync(join(tmpdir(), 'family-discovery-'));
  context.after(() => rmSync(dir, { recursive: true }));
  const path = join(dir, 'local.json');
  writeFileSync(path, JSON.stringify(catalog));

  const result = spawnSync(process.execPath, [helper, '--catalog', path, '--stdin'], {
    input: 'Find a design in Poster Studio, for private-marker-from-request',
    encoding: 'utf8',
  });
  assert.equal(result.status, 0, result.stderr);
  assert.doesNotMatch(result.stdout, /private-marker/);
  const match = JSON.parse(result.stdout);
  assert.equal(match.evidenceScope, 'local');
  assert.deepEqual(match.identities.map(({ id }) => id), ['team', 'personal']);
  assert.deepEqual(match.readiness.map(({ identityId }) => identityId), ['team']);
  assert.equal(match.nextAction, 'resolve_identity');
});
