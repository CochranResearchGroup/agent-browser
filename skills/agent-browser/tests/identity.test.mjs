import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const router = fileURLToPath(new URL('../scripts/route-identity.mjs', import.meta.url));
const team = { id: 'team', label: 'Team workspace', ref: 'fixture:identity/team',
  profileRef: 'fixture:profile/shared' };
const personal = { id: 'personal', label: 'Personal workspace', ref: 'fixture:identity/personal',
  profileRef: 'fixture:profile/shared' };
const discovery = {
  status: 'matched', evidenceScope: 'synthetic', application: { id: 'poster-studio' },
  identities: [team, personal],
};

function route(fields = {}, args = [], expectedExit = 0) {
  const result = spawnSync(process.execPath, [router, ...args], {
    input: JSON.stringify({ discovery, ...fields }), encoding: 'utf8',
  });
  assert.equal(result.status, expectedExit, result.stderr);
  return JSON.parse(result.stdout);
}

test('an explicit workspace selects its existing profile but requires observation', () => {
  assert.deepEqual(route({ explicit: 'TEAM workspace' }), {
    status: 'selected', evidenceScope: 'synthetic', applicationId: 'poster-studio',
    identity: { id: 'team', ref: 'fixture:identity/team', profileRef: 'fixture:profile/shared' },
    source: 'explicit', nextAction: 'observe_workspace',
  });
});

function settingsFile(context, applications, scope = 'synthetic') {
  const directory = mkdtempSync(join(tmpdir(), 'family-identity-'));
  context.after(() => rmSync(directory, { recursive: true }));
  const path = join(directory, 'settings.json');
  writeFileSync(path, JSON.stringify({ schemaVersion: 1, scope, applications }), { mode: 0o600 });
  return ['--settings', path];
}

test('private settings persist across invocations and keep project and app precedence', (context) => {
  const sharedAddress = 'shared@example.invalid';
  const options = settingsFile(context, [
    {
      applicationId: 'poster-studio',
      aliases: [
        { name: 'Studio team', identityId: 'team' },
        { name: sharedAddress, identityId: 'team' },
        { name: sharedAddress, identityId: 'personal' },
      ],
      projects: [
        { projectId: 'studio-brief', identityId: 'personal' },
        { projectId: 'retired-project', identityId: 'retired' },
      ],
      preferredIdentityId: 'team',
    },
    { applicationId: 'notebook', preferredIdentityId: 'personal' },
  ]);
  const explicit = route({ explicit: 'Studio team', project: 'studio-brief' }, options);
  assert.equal(explicit.identity.id, 'team');
  assert.equal(explicit.source, 'explicit');
  const project = route({ project: 'studio-brief' }, options);
  assert.equal(project.identity.id, 'personal');
  assert.equal(project.source, 'project');
  const preferred = route({ project: 'another-project' }, options);
  assert.equal(preferred.identity.id, 'team');
  assert.equal(preferred.source, 'preferred');
  const otherApp = route({ project: 'studio-brief', discovery: {
    ...discovery, application: { id: 'notebook' },
  } }, options);
  assert.equal(otherApp.identity.id, 'personal');
  assert.equal(otherApp.source, 'preferred');

  const ambiguous = route({ explicit: sharedAddress, project: 'studio-brief' }, options);
  assert.equal(ambiguous.status, 'ambiguous_identity');
  assert.deepEqual(ambiguous.candidateIds, ['team', 'personal']);
  assert.doesNotMatch(JSON.stringify(ambiguous), /shared@example/);
  assert.equal(route().status, 'ambiguous_identity');

  const unavailable = route({ project: 'retired-project' }, options);
  assert.equal(unavailable.status, 'identity_unavailable');
  assert.equal(unavailable.identity.id, 'retired');
  assert.equal(unavailable.source, 'project');
  assert.equal(route({ explicit: 'typo in explicit workspace' }, options).status,
    'identity_unavailable');
  const missingProfile = route({ explicit: 'personal', discovery: {
    ...discovery, identities: [team, { ...personal, profileRef: undefined }],
  } }, options);
  assert.equal(missingProfile.status, 'identity_unavailable');
  assert.equal(missingProfile.identity.id, 'personal');

  assert.equal(route({ discovery: { ...discovery, evidenceScope: 'local' } }, options, 2).status,
    'invalid_settings');
});

const taskRef = 'fixture:task/design-search';
const observed = {
  evidenceScope: 'synthetic', applicationId: 'poster-studio', taskRef,
  profileRef: 'fixture:profile/shared', identityRef: 'fixture:identity/personal',
  evidenceRef: 'fixture:evidence/before',
};
const correction = {
  action: 'switch_workspace',
  authorized: true,
  applicationId: 'poster-studio',
  taskRef,
  profileRef: 'fixture:profile/shared',
  observedEvidenceRef: 'fixture:evidence/before',
  fromIdentityRef: 'fixture:identity/personal',
  toIdentityRef: 'fixture:identity/team',
  switchScope: 'shared',
  exclusiveAccess: true,
  peerImpact: 'none',
  coordinationRef: 'fixture:coordination/exclusive',
};

test('the intended account and workspace must be observed on the exact task and profile', () => {
  const request = { taskRef, explicit: 'team' };
  assert.equal(route({ ...request, observation: observed }).status, 'workspace_mismatch');
  const matching = { ...observed, identityRef: 'fixture:identity/team' };
  for (const wrongScope of [
    { taskRef: 'fixture:task/peer' }, { profileRef: 'fixture:profile/other' },
    { applicationId: 'notebook' }, { evidenceScope: 'local' }, { evidenceRef: undefined },
  ]) {
    assert.equal(route({ ...request, observation: { ...matching, ...wrongScope } }).status,
      'workspace_unverified');
  }
  const verified = route({ ...request, observation: matching });
  assert.equal(verified.status, 'verified');
  assert.equal(verified.workspaceEvidenceRef, 'fixture:evidence/before');
  assert.equal(verified.evidenceScope, 'synthetic');
});

test('an authorized switch requires peer safety and a fresh matching observation afterward', () => {
  const request = { taskRef, explicit: 'team', observation: observed };
  const allowed = route({ ...request, correction });
  assert.equal(allowed.status, 'correction_allowed');
  assert.equal(allowed.nextAction, 'simulate_switch_then_observe');
  const taskLocal = route({ ...request, correction: {
    ...correction, switchScope: 'task', exclusiveAccess: false,
  } });
  assert.equal(taskLocal.status, 'correction_allowed');
  for (const blocker of [
    { exclusiveAccess: false }, { peerImpact: 'possible' }, { peerImpact: undefined },
    { authorized: false }, { action: 'logout' }, { action: 'reset' },
    { toIdentityRef: 'fixture:identity/other' }, { observedEvidenceRef: 'fixture:evidence/old' },
  ]) {
    assert.equal(route({ ...request, correction: { ...correction, ...blocker } }).status,
      'correction_refused');
  }
  const stale = { ...observed, identityRef: 'fixture:identity/team' };
  assert.equal(route({ ...request, observation: stale, correction }).status, 'workspace_unverified');
  const after = { ...stale, evidenceRef: 'fixture:evidence/after' };
  const verified = route({ ...request, observation: after, correction });
  assert.equal(verified.status, 'verified');
  assert.equal(verified.workspaceEvidenceRef, 'fixture:evidence/after');
});

test('a discovery result cannot make two workspaces verifiable with the same owner identity reference', () => {
  const duplicateRef = { ...discovery, identities: [team, { ...personal, ref: team.ref }] };
  assert.equal(route({ explicit: 'personal', discovery: duplicateRef }, [], 2).status,
    'invalid_request');
});

test('the bundled synthetic discovery feeds identity routing without rewriting the catalog', () => {
  const skill = new URL('../', import.meta.url);
  const discoveryHelper = fileURLToPath(new URL('scripts/discover-family.mjs', skill));
  const catalog = fileURLToPath(new URL('templates/automation-family.synthetic.json', skill));
  const result = spawnSync(process.execPath, [
    discoveryHelper, '--catalog', catalog, '--', 'Find a design in Poster Studio',
  ], { encoding: 'utf8' });
  assert.equal(result.status, 0, result.stderr);
  const selection = route({ discovery: JSON.parse(result.stdout) });
  assert.equal(selection.status, 'selected');
  assert.equal(selection.source, 'sole_candidate');
  assert.equal(selection.identity.profileRef, 'fixture:profiles/team');
});
