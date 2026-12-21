import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const script = fileURLToPath(new URL('../scripts/family-correction.mjs', import.meta.url));
const time = second => {
  const utc = `2026-01-01T00:00:${String(second).padStart(2, '0')}Z`;
  return { earliestUtc: utc, latestUtc: utc };
};
const binding = {
  applicationId: 'poster-studio', capabilityId: 'design-status', identityId: 'team',
  methodId: 'browser', profileRef: 'fixture:profile', workspaceRef: 'fixture:team',
  revision: 'poster-v1', dependencies: { browser: 'fixture-browser-v1', identity: 'team-v1' },
};
const procedure = {
  guideRef: 'fixture:poster-status', effect: 'read_only', sensitive: false,
  assertionIds: ['same-design', 'status-read'], readLocator: { role: 'status', name: 'State' },
};
const target = {
  ...binding, authorRef: 'guide-owner', baseline: 'documented', baselineRef: 'fixture:baseline',
  significant: false, assertionIds: procedure.assertionIds, maxAgeMs: 5_000,
};
const corrected = { ...procedure, readLocator: { role: 'status', name: 'Design status' } };

function observe(revision, second, updates = {}) {
  return {
    ...binding, revision, ref: `fixture:evidence/${second}`, observedAt: time(second),
    observerRef: 'fixture:worker', kind: 'ordinary', evidenceKind: 'fixture', outcome: 'success',
    passedAssertions: procedure.assertionIds, durationMs: 3, limitationCodes: ['fixture-only'],
    ...updates,
  };
}

function store(t) {
  const directory = mkdtempSync(join(tmpdir(), 'family-correction-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return {
    directory,
    request(packet) {
      const result = spawnSync(process.execPath, [script, directory], {
        input: JSON.stringify(packet), encoding: 'utf8',
      });
      assert.match(result.stdout, /^\{/u, result.stderr);
      return JSON.parse(result.stdout);
    },
  };
}

function initialize(request, changes = {}) {
  const result = request({
    action: 'initialize', operationId: 'initialize', evidenceScope: 'synthetic', target, procedure,
    ...changes,
  });
  assert.equal(result.status, 'initialized');
  return result.active;
}

function capture(request, expectedHead, changes = {}) {
  const result = request({
    action: 'capture', operationId: 'capture', expectedHead, procedure: corrected,
    authorRef: 'repair-author', asOf: time(2),
    sourceObservation: observe('poster-v1', 1, { outcome: 'failure', passedAssertions: ['same-design'] }),
    ...changes,
  });
  assert.equal(result.status, 'captured');
  return result.candidate;
}

function promote(request, head, revision, changes = {}) {
  return request({
    action: 'promote', operationId: 'promote', expectedHead: head, revision,
    asOf: time(4), currentDependencies: binding.dependencies, observations: [observe(revision, 3)], ...changes,
  });
}

test('promotes an observed narrow correction, reuses it and restores its predecessor', t => {
  const { request } = store(t);
  const before = initialize(request);
  const staged = capture(request, before.head);
  assert.equal(request({ action: 'inspect' }).active.revision, 'poster-v1');

  const fixture = [{ role: 'status', name: 'Design status', text: 'archived' }];
  const read = ({ readLocator }) => fixture.find(row =>
    row.role === readLocator.role && row.name === readLocator.name)?.text;
  assert.equal(read(before.procedure), undefined);
  assert.equal(read(staged.procedure), 'archived');

  const promoted = promote(request, before.head, staged.revision);
  assert.equal(promoted.status, 'promoted');
  assert.equal(promoted.evidence.evidenceKind, 'fixture');
  assert.deepEqual(promoted.evidence.limitationCodes, ['fixture-only']);
  const reused = request({ action: 'inspect' });
  assert.deepEqual(reused.binding, { ...binding, revision: staged.revision });
  assert.equal(read(reused.active.procedure), 'archived');
  assert.deepEqual(request({ action: 'lookup', operationId: 'promote' }).result, promoted);

  const back = request({ action: 'rollback', operationId: 'rollback', expectedHead: promoted.active.head });
  assert.equal(back.status, 'rolled_back');
  assert.equal(back.active.revision, 'poster-v1');
  assert.notEqual(back.active.head, before.head);
  assert.deepEqual(request({ action: 'lookup', operationId: 'capture' }).result.candidate, staged);
  assert.deepEqual(request({ action: 'lookup', operationId: 'promote' }).result, promoted);
});

test('requires owner reconciliation before verifying a correction after an uncertain outcome', t => {
  const { request } = store(t);
  const { head } = initialize(request);
  const { revision } = capture(request, head, {
    sourceObservation: observe('poster-v1', 1, { outcome: 'uncertain', passedAssertions: [] }),
    originalOperationRef: 'fixture:submission/original',
  });
  assert.equal(promote(request, head, revision).code, 'original_operation_unreconciled');
  assert.equal(promote(request, head, revision, { retry: true }).code, 'invalid_request');
  const reconciliation = {
    action: 'reconcile', operationId: 'reconcile', expectedHead: head, revision, asOf: time(4),
    receipt: {
      originalOperationRef: 'fixture:submission/original', ref: 'fixture:lookup/original',
      evidenceKind: 'fixture', outcome: 'completed', observedAt: time(3),
    },
  };
  assert.equal(request({
    ...reconciliation, receipt: { ...reconciliation.receipt, originalOperationRef: 'fixture:peer' },
  }).code, 'reconciliation_binding_mismatch');
  assert.equal(request({
    ...reconciliation, receipt: { ...reconciliation.receipt, outcome: 'not_observed' },
  }).code, 'original_operation_unreconciled');
  assert.equal(request(reconciliation).status, 'reconciled');
  assert.equal(promote(request, head, revision).code, 'verification_predates_reconciliation');
  const promoted = promote(request, head, revision, {
    asOf: time(6), observations: [observe(revision, 5)],
  });
  assert.equal(promoted.status, 'promoted');
  assert.equal(promoted.reconciliationRef, 'fixture:lookup/original');
});

test('binds fresh proof and current dependencies to the staged revision', t => {
  const { request } = store(t);
  const { head } = initialize(request);
  const { revision } = capture(request, head);
  for (const [code, changes] of [
    ['dependencies_changed', { currentDependencies: { ...binding.dependencies, browser: 'new-browser' } }],
    ['verification_binding_mismatch', { observations: [observe('poster-v1', 3)] }],
    ['verification_binding_mismatch', { observations: [observe(revision, 3, { workspaceRef: 'fixture:peer' })] }],
    ['verification_binding_mismatch', { observations: [observe(revision, 3, { dependencies: { browser: 'other' } })] }],
    ['verification_predates_capture', { observations: [observe(revision, 2)] }],
    ['evidence_expired', { asOf: time(8) }],
    ['assertions_incomplete', { observations: [observe(revision, 3, { passedAssertions: ['same-design'] })] }],
    ['evidence_scope_mismatch', {
      observations: [observe(revision, 3, { evidenceKind: 'authorized_installed', authorityRef: 'installed:run' })],
    }],
  ]) {
    assert.equal(promote(request, head, revision, changes).code, code);
    assert.equal(request({ action: 'inspect' }).active.revision, 'poster-v1');
  }
});

test('retains a proposal while refusing changed assertions, new effects and sensitive procedure changes', t => {
  const { request } = store(t);
  const { head } = initialize(request);
  for (const [id, procedure] of [
    ['assertions', { ...corrected, assertionIds: ['same-design'] }],
    ['effect', { ...corrected, effect: 'external_write' }],
    ['sensitive', { ...corrected, sensitive: true }],
    ['guide', { ...corrected, guideRef: 'fixture:peer-guide' }],
  ]) {
    const candidate = capture(request, head, { operationId: `capture-${id}`, procedure });
    assert.equal(promote(request, head, candidate.revision).code, 'explicit_review_required');
    assert.deepEqual(request({ action: 'lookup', operationId: `capture-${id}` }).result.candidate, candidate);
  }
  assert.equal(request({ action: 'inspect' }).active.revision, 'poster-v1');
});

test('concurrent promotions have one winner and old candidates stay stale after rollback', async t => {
  const { directory, request } = store(t);
  const { head } = initialize(request);
  const proposals = ['first', 'second'].map(id => {
    const { revision } = capture(request, head, { operationId: `capture-${id}` });
    return {
      action: 'promote', operationId: `promote-${id}`, expectedHead: head, revision, asOf: time(4),
      currentDependencies: binding.dependencies, observations: [observe(revision, 3)],
    };
  });
  const results = await Promise.all(proposals.map(packet => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [script, directory], { stdio: ['pipe', 'pipe', 'inherit'] });
    let output = '';
    child.stdout.setEncoding('utf8').on('data', chunk => { output += chunk; });
    child.on('error', reject);
    child.on('close', () => resolve(JSON.parse(output)));
    child.stdin.end(JSON.stringify(packet));
  })));
  const winners = results.filter(result => result.status === 'promoted');
  assert.equal(winners.length, 1);
  const loserIndex = results.findIndex(result => result.status === 'refused');
  assert.ok(['revision_conflict', 'concurrent_write'].includes(results[loserIndex].code));
  const winner = winners[0];
  const previousRequest = proposals[1 - loserIndex];
  assert.deepEqual(request(previousRequest), winner);
  assert.equal(request({ ...previousRequest, asOf: time(6) }).code, 'operation_conflict');
  assert.equal(request({ action: 'inspect' }).active.revision, winner.active.revision);
  const back = request({ action: 'rollback', operationId: 'rollback', expectedHead: winner.active.head });
  assert.equal(back.active.revision, 'poster-v1');
  const loser = proposals[loserIndex];
  assert.equal(request({ ...loser, expectedHead: back.active.head }).code, 'candidate_parent_conflict');
  assert.deepEqual(request(previousRequest), winner);
  assert.equal(request({ action: 'inspect' }).active.revision, 'poster-v1');
});

test('preserves readiness independent acceptance and rejects fixture evidence in a local journal', t => {
  const { request } = store(t);
  const installed = { evidenceKind: 'authorized_installed', authorityRef: 'fixture-shape:approved-run' };
  const { head } = initialize(request, { evidenceScope: 'local', target: { ...target, significant: true } });
  const { revision } = capture(request, head, {
    sourceObservation: observe('poster-v1', 1, { ...installed, outcome: 'failure', passedAssertions: [] }),
  });
  assert.equal(promote(request, head, revision).code, 'evidence_scope_mismatch');
  assert.equal(promote(request, head, revision, {
    observations: [observe(revision, 3, installed)],
  }).code, 'independent_acceptance_required');
  const result = promote(request, head, revision, {
    observations: [observe(revision, 3, {
      ...installed, kind: 'independent_acceptance', candidateAuthorRef: 'repair-author',
      discoveryRef: 'fixture-shape:ordinary-discovery',
    })],
  });
  assert.equal(result.status, 'promoted');
  assert.equal(result.evidence.acceptanceRef, 'fixture:evidence/3');
});
