import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { evaluateReadiness } from '../scripts/family-readiness.mjs';

const script = fileURLToPath(new URL('../scripts/family-maintenance.mjs', import.meta.url));
const scope = {
  applicationId: 'canva', capabilityId: 'find-design', identityId: 'private-account',
  methodId: 'canva-browser', profileRef: 'private:profile', workspaceRef: 'private:workspace',
  revision: 'guide-v1', dependencies: { browser: 'browser-v3' },
};
const target = {
  ...scope, baseline: 'documented', baselineRef: 'private:guide',
  significant: false, authorRef: 'private:author', assertionIds: ['exact-design'], maxAgeMs: 600_000,
};
const time = utc => ({ earliestUtc: utc, latestUtc: utc });
const observation = {
  ...scope, ref: 'private:receipt', evidenceKind: 'fixture', kind: 'ordinary',
  observerRef: 'private:observer', observedAt: time('2030-01-01T00:04:00Z'),
  outcome: 'failure', passedAssertions: [], durationMs: 75, limitationCodes: ['private-detail'],
};
const check = {
  id: 'check-1', kind: 'passive', owner: 'canva-guide',
  scope, demand: 4, interventions: 2, cost: 1, benefit: 5,
};
const readiness = {
  schemaVersion: 1, evidenceScope: 'synthetic', asOf: time('2030-01-01T00:10:00Z'),
  targets: [target], observations: [observation],
};

function invoke(operation, input, ...args) {
  const result = spawnSync(process.execPath, [script, operation, ...args], {
    input: input === undefined ? '' : JSON.stringify(input), encoding: 'utf8',
  });
  assert.ok(result.stdout, result.stderr);
  return { exit: result.status, data: JSON.parse(result.stdout) };
}

test('passive maintenance projects existing readiness and groups a redacted failure with a next action', () => {
  const previous = evaluateReadiness({ ...readiness, observations: [] });
  const { exit, data } = invoke('report', { readiness: { ...readiness, previous }, checks: [check] });
  assert.equal(exit, 0);
  assert.equal(data.evidenceScope, 'synthetic');
  assert.deepEqual(data.checks[0], {
    id: 'check-1', status: 'checked', state: 'degraded', reason: 'observed_failure',
    evidenceKind: 'fixture', durationMs: 75, limitationCount: 1,
    change: { from: 'documented', to: 'degraded', fields: ['state', 'reason', 'ref'] },
  });
  assert.deepEqual(data.backlog, [{
    owner: 'canva-guide', failureKind: 'observed_failure', checkIds: ['check-1'],
    demand: 4, failures: 1, interventions: 2, cost: 1, benefit: 5,
    score: 11, nextAction: 'inspect_failed_assertions',
  }]);
  assert.equal(data.dispatch, 'requires_separate_authorization');
  assert.doesNotMatch(JSON.stringify(data), /private|canva-browser|guide-v1|browser-v3/);
});

test('the CLI stores private schedule revisions, rejects stale writes and can restore prior settings', t => {
  const directory = mkdtempSync(join(tmpdir(), 'family-maintenance-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const read = () => invoke('schedule-read', undefined, directory);
  const write = (expectedRevision, schedule) => invoke('schedule-write', { expectedRevision, schedule }, directory);
  const initial = read();
  assert.deepEqual(initial, {
    exit: 0,
    data: {
      schemaVersion: 1, revision: 0, schedule: { enabled: false, intervalMinutes: 1440, checkIds: [] },
      status: 'configured_only',
    },
  });

  const enabled = { enabled: true, intervalMinutes: 60, checkIds: ['check-1'] };
  assert.deepEqual(write(0, enabled), read());
  assert.equal(read().data.revision, 1);
  assert.deepEqual(read().data.schedule, enabled);
  assert.equal(write(0, initial.data.schedule).data.code, 'schedule_revision_conflict');
  assert.equal(write(1, { ...enabled, paid: true }).data.code, 'invalid_schedule');
  assert.equal(write(1, initial.data.schedule).exit, 0);
  assert.equal(read().data.revision, 2);
  assert.deepEqual(read().data.schedule, initial.data.schedule);
  assert.equal(statSync(join(directory, 'schedule-2.json')).mode & 0o777, 0o600);

  chmodSync(directory, 0o755);
  assert.equal(read().data.code, 'private_schedule_directory_required');
  assert.deepEqual(readdirSync(directory).sort(), ['schedule-1.json', 'schedule-2.json']);
});

test('installed evidence and a maintenance grant stay in their exact workspace and revision', () => {
  const peer = { ...target, workspaceRef: 'private:peer' };
  const oldRevision = { ...target, revision: 'guide-v0' };
  const local = {
    ...readiness, evidenceScope: 'local', targets: [target, peer],
    observations: [{ ...observation, evidenceKind: 'authorized_installed', authorityRef: 'private:historical-grant' }],
  };
  const checks = [check, { ...check, id: 'check-peer', scope: peer }];
  const authorization = { kind: 'passive', ref: 'private:current-grant', bindings: [scope] };
  const result = invoke('report', { readiness: local, checks, authorization });
  assert.equal(result.exit, 0);
  assert.equal(result.data.evidenceScope, 'local');
  assert.equal(result.data.checks[0].evidenceKind, 'authorized_installed');
  assert.deepEqual(result.data.checks[1], { id: 'check-peer', status: 'refused', reason: 'passive_authorization_required' });
  assert.doesNotMatch(JSON.stringify(result.data), /private/);

  const stale = invoke('report', { readiness: local, checks, authorization: { ...authorization, bindings: [oldRevision] } });
  assert.equal(stale.data.backlog.length, 0);
  assert.ok(stale.data.checks.every(row => row.reason === 'passive_authorization_required'));

  const mixed = invoke('report', { readiness: { ...local, observations: [observation] }, checks, authorization });
  assert.equal(mixed.exit, 2);
  assert.equal(mixed.data.code, 'evidence_scope_mismatch');
});

test('paid, persistent and other active proposals stay refused even with a matching passive grant', () => {
  const local = { ...readiness, evidenceScope: 'local', observations: [] };
  const authorization = { kind: 'passive', ref: 'private:grant', bindings: [scope] };
  for (const kind of ['paid', 'persistent', 'reversible', 'external', 'sensitive']) {
    const result = invoke('report', { readiness: local, checks: [{ ...check, kind }], authorization });
    assert.deepEqual(result.data.checks, [{
      id: 'check-1', status: 'refused', reason: 'active_check_requires_separate_authorization',
    }]);
    assert.deepEqual(result.data.backlog, []);
  }
});

test('a proposed schedule selects passive checks, and disabling it leaves all checks unrun', () => {
  const peer = { ...target, workspaceRef: 'private:peer' };
  const localChecks = [check, { ...check, id: 'check-peer', scope: peer }];
  const input = { readiness: { ...readiness, targets: [target, peer] }, checks: localChecks };
  const schedule = { enabled: true, intervalMinutes: 60, checkIds: ['check-peer'] };
  const selected = invoke('report', { ...input, schedule });
  assert.deepEqual(selected.data.checks.map(row => row.status), ['not_scheduled', 'checked']);
  const disabled = invoke('report', { ...input, schedule: { ...schedule, enabled: false } });
  assert.deepEqual(disabled.data.checks.map(row => row.status), ['not_scheduled', 'not_scheduled']);
  assert.deepEqual(disabled.data.backlog, []);
  const unknown = invoke('report', { ...input, schedule: { ...schedule, checkIds: ['check-other'] } });
  assert.equal(unknown.data.code, 'unknown_scheduled_check');
});

test('backlog combines matching failures across bindings and ranks owners using costs and benefit', () => {
  const peer = { ...target, workspaceRef: 'private:peer' };
  const other = { ...target, workspaceRef: 'private:other' };
  const peerFailure = { ...observation, workspaceRef: peer.workspaceRef, ref: 'private:peer-failure' };
  const otherFailure = { ...observation, workspaceRef: other.workspaceRef, ref: 'private:other-failure' };
  const earlierFailure = { ...observation, observedAt: time('2030-01-01T00:03:00Z'), ref: 'private:earlier-failure' };
  const checks = [
    { ...check, id: 'check-other', owner: 'other-owner', scope: other, cost: 5 },
    check,
    { ...check, id: 'check-peer', scope: peer },
  ];
  const result = invoke('report', {
    readiness: {
      ...readiness, targets: [target, peer, other],
      observations: [observation, peerFailure, otherFailure, earlierFailure],
    },
    checks,
  });
  assert.equal(result.exit, 0);
  assert.deepEqual(result.data.backlog.map(({ owner, checkIds, failures, score }) => ({ owner, checkIds, failures, score })), [
    { owner: 'canva-guide', checkIds: ['check-1', 'check-peer'], failures: 3, score: 23 },
    { owner: 'other-owner', checkIds: ['check-other'], failures: 1, score: 7 },
  ]);
});
