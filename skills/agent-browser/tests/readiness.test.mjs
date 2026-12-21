import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('../scripts/family-readiness.mjs', import.meta.url));
const scope = {
  applicationId: 'poster-studio', capabilityId: 'find-design', identityId: 'team',
  methodId: 'poster-browser', profileRef: 'fixture:profile/team', workspaceRef: 'fixture:workspace/team',
  revision: 'guide-v1', dependencies: { application: 'studio-v2', browser: 'browser-v3', binding: 'team-v4' },
};
const target = {
  ...scope, baseline: 'documented', baselineRef: 'fixture:guide/search',
  significant: true, authorRef: 'fixture:agent/author', assertionIds: ['exact-design'], maxAgeMs: 600_000,
};
function packet(overrides = {}) {
  return {
    schemaVersion: 1,
    evidenceScope: 'synthetic',
    asOf: { earliestUtc: '2030-01-01T00:10:00.000Z', latestUtc: '2030-01-01T00:10:00.100Z' },
    targets: [target], observations: [], ...overrides,
  };
}
function observation(overrides = {}) {
  const record = {
    ...scope, ref: 'fixture:receipt/search', evidenceKind: 'fixture',
    observedAt: '2030-01-01T00:04:00.000Z', durationMs: 51,
    observerRef: target.authorRef, kind: 'ordinary', outcome: 'success',
    passedAssertions: ['exact-design'], limitationCodes: ['fixture-only'], ...overrides,
  };
  const at = record.observedAt;
  if (typeof at === 'string') record.observedAt = { earliestUtc: at, latestUtc: at };
  return record;
}
function invoke(input) {
  return spawnSync(process.execPath, [script], { input: JSON.stringify(input), encoding: 'utf8' });
}
function report(input) {
  const result = invoke(input);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return JSON.parse(result.stdout);
}

test('documented procedures become tested with scoped observable success', () => {
  assert.equal(report(packet()).coverage[0].state, 'documented');
  const result = report(packet({ observations: [observation()] }));
  assert.equal(result.evidenceScope, 'synthetic');
  const [row] = result.coverage;
  assert.equal(row.state, 'tested');
  assert.equal(row.reason, 'independent_acceptance_required');
  assert.equal(row.ref, 'fixture:receipt/search');
  assert.equal(row.durationMs, 51);
  assert.deepEqual(row.limitationCodes, ['fixture-only']);
});

function acceptance(overrides = {}) {
  return observation({
    kind: 'independent_acceptance', candidateAuthorRef: target.authorRef,
    observerRef: 'fixture:agent/fresh', discoveryRef: 'fixture:discovery/ordinary-route', ...overrides,
  });
}

test('independent acceptance must prove the outcome through ordinary discovery', () => {
  for (const unproven of [
    acceptance({ observerRef: target.authorRef }),
    acceptance({ candidateAuthorRef: 'fixture:agent/other' }),
  ]) {
    assert.equal(report(packet({ observations: [unproven] })).coverage[0].state, 'tested');
  }
  const missingAssertion = acceptance({ passedAssertions: [] });
  assert.equal(report(packet({ observations: [missingAssertion] })).coverage[0].state, 'degraded');
  const result = report(packet({ observations: [acceptance()] }));
  assert.equal(result.coverage[0].state, 'qualified');
  assert.equal(result.coverage[0].acceptanceRef, 'fixture:receipt/search');
});

test('matching work refreshes acceptance while an expired gap or failed verification breaks it', () => {
  const accepted = acceptance({ observedAt: '2030-01-01T00:00:00Z' });
  const refreshed = report(packet({ observations: [observation({ ref: 'fixture:receipt/refresh' }), accepted] }));
  assert.equal(refreshed.coverage[0].state, 'qualified');
  assert.equal(refreshed.coverage[0].ref, 'fixture:receipt/refresh');
  assert.equal(refreshed.coverage[0].acceptanceRef, accepted.ref);
  assert.equal(report(packet({ observations: [accepted] })).coverage[0].reason, 'evidence_expired');

  const failed = observation({ ref: 'fixture:receipt/failure', outcome: 'failure', passedAssertions: [] });
  const degraded = report(packet({ observations: [accepted, failed] })).coverage[0];
  assert.equal(degraded.state, 'degraded');
  assert.equal(degraded.ref, failed.ref);
  const resumed = observation({ ref: 'fixture:receipt/resumed', observedAt: '2030-01-01T00:09:00Z' });
  assert.equal(report(packet({ observations: [accepted, failed, resumed] })).coverage[0].state, 'tested');
  const staleAcceptance = acceptance({ observedAt: '2029-12-31T23:50:00Z' });
  assert.equal(report(packet({ observations: [staleAcceptance, resumed] })).coverage[0].state, 'tested');
});

test('different methods, profiles, workspaces and identities cannot inherit readiness', () => {
  const overrides = [
    { methodId: 'poster-api' }, { profileRef: 'fixture:profile/other' },
    { workspaceRef: 'fixture:workspace/other' }, { identityId: 'other' },
    { applicationId: 'draw-studio' }, { capabilityId: 'edit-design' },
  ];
  for (const change of overrides) {
    const candidate = { ...target, ...change };
    const rows = report(packet({ targets: [target, candidate], observations: [acceptance()] })).coverage;
    assert.deepEqual(rows.map(row => row.state), ['qualified', 'documented']);
  }
});

test('a changed guide or dependency invalidates only matching affected coverage and reports the difference', () => {
  const peer = { ...target, workspaceRef: 'fixture:workspace/peer' };
  const observations = [acceptance(), acceptance({ workspaceRef: peer.workspaceRef, ref: 'fixture:receipt/peer' })];
  const previous = report(packet({ targets: [target, peer], observations }));
  const changedGuide = { ...target, revision: 'guide-v2' };
  const changedBrowser = { ...target, dependencies: { ...scope.dependencies, browser: 'browser-v5' } };
  for (const candidate of [changedGuide, changedBrowser]) {
    const result = report(packet({ targets: [candidate, peer], observations, previous }));
    assert.deepEqual(result.coverage.map(row => row.state), ['degraded', 'qualified']);
    assert.equal(result.coverage[0].historicalRef, observations[0].ref);
    assert.equal(result.changes.length, 1);
    const [change] = result.changes;
    assert.equal(change.workspaceRef, target.workspaceRef);
    assert.equal(change.from.state, 'qualified');
    assert.equal(change.to.state, 'degraded');
    assert.ok(change.fields.includes(candidate === changedGuide ? 'revision' : 'dependencies'));
  }
});

test('declared discovery, blocking and retirement remain visible and uncertain outcomes are blocked', () => {
  for (const state of ['discovered', 'blocked', 'retired']) {
    assert.equal(report(packet({ targets: [{ ...target, baseline: state }] })).coverage[0].state, state);
  }
  const uncertain = observation({ outcome: 'uncertain', passedAssertions: [] });
  assert.equal(report(packet({ observations: [uncertain] })).coverage[0].reason, 'outcome_uncertain');
});

test('synthetic evidence cannot qualify local targets and local comparison remains in scope', () => {
  const wrongEvidence = invoke(packet({ evidenceScope: 'local', observations: [acceptance()] }));
  assert.equal(wrongEvidence.status, 2);
  assert.equal(JSON.parse(wrongEvidence.stdout).code, 'evidence_scope_mismatch');
  const installed = acceptance({ evidenceKind: 'authorized_installed', authorityRef: 'test:authority/local-run' });
  const local = report(packet({ evidenceScope: 'local', observations: [installed] }));
  assert.equal(local.coverage[0].evidenceKind, 'authorized_installed');
  const wrongComparison = invoke(packet({ previous: local }));
  assert.equal(wrongComparison.status, 2);
  assert.equal(JSON.parse(wrongComparison.stdout).code, 'invalid_previous_report');
});

test('qualified time bounds prevent unconfirmed ordering and expire at the conservative risk boundary', () => {
  const crossing = observation({ observedAt: {
    earliestUtc: '2030-01-01T00:09:59.999999999Z', latestUtc: '2030-01-01T00:10:00.000000001Z',
  } });
  const unconfirmed = invoke(packet({ observations: [crossing] }));
  assert.equal(unconfirmed.status, 2);
  assert.equal(JSON.parse(unconfirmed.stdout).code, 'observation_time_unconfirmed');

  const uncertainExpiry = acceptance({ observedAt: {
    earliestUtc: '2030-01-01T00:00:00.099999999Z', latestUtc: '2030-01-01T00:00:00.100000001Z',
  } });
  assert.equal(report(packet({ observations: [uncertainExpiry] })).coverage[0].reason, 'evidence_expired');
  const simultaneous = [acceptance(), observation({ ref: 'fixture:receipt/overlap', outcome: 'failure' })];
  const conflict = invoke(packet({ observations: simultaneous }));
  assert.equal(conflict.status, 2);
  assert.equal(JSON.parse(conflict.stdout).code, 'ambiguous_observation_order');
});
