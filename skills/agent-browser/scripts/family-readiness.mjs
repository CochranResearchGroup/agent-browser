import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const scopeFields = ['applicationId', 'capabilityId', 'identityId', 'methodId', 'profileRef', 'workspaceRef'];
const baselineStates = ['discovered', 'documented', 'blocked', 'retired'];
const readinessStates = [...baselineStates, 'tested', 'qualified', 'degraded'];
const label = /^[a-zA-Z0-9][a-zA-Z0-9._:/@-]{0,255}$/;

function requireValid(condition, code) {
  if (!condition) throw new Error(code);
}

function record(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function identifier(value) {
  return typeof value === 'string' && label.test(value);
}

function uniqueIdentifiers(values) {
  return Array.isArray(values) && values.every(identifier) && new Set(values).size === values.length;
}

function binding(value) {
  requireValid(record(value), 'invalid_binding');
  const scope = Object.fromEntries(scopeFields.map(field => [field, value[field]]));
  requireValid(scopeFields.every(field => identifier(scope[field]) ||
    (field === 'profileRef' && scope[field] === null)), 'invalid_scope');
  requireValid(identifier(value.revision) && record(value.dependencies), 'invalid_revision');
  const revisions = Object.keys(value.dependencies).sort();
  requireValid(revisions.length > 0 && revisions.every(key =>
    identifier(key) && identifier(value.dependencies[key])), 'invalid_dependencies');
  const dependencies = Object.fromEntries(revisions.map(key => [key, value.dependencies[key]]));
  return { ...scope, revision: value.revision, dependencies };
}

function scopeKey(value) {
  return JSON.stringify(scopeFields.map(field => value[field]));
}

function timestamp(value) {
  const match = typeof value === 'string' && /^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.(\d{1,9}))?Z$/.exec(value);
  requireValid(match, 'invalid_timestamp');
  const ms = Date.parse(`${match[1]}Z`);
  requireValid(Number.isFinite(ms) && new Date(ms).toISOString().slice(0, 19) === match[1], 'invalid_timestamp');
  return BigInt(ms) * 1_000_000n + BigInt((match[2] ?? '').padEnd(9, '0'));
}

function timeBounds(value) {
  requireValid(record(value), 'invalid_time_bounds');
  const earliest = timestamp(value.earliestUtc);
  const latest = timestamp(value.latestUtc);
  requireValid(earliest <= latest, 'invalid_time_bounds');
  return { earliest, latest };
}

function driftFrom(observations, current) {
  const successes = observations.filter(({ observation }) => observation.outcome === 'success');
  const historical = successes.reduce((latest, item) => {
    if (!latest || item.at.latest > latest.at.latest) return item;
    return latest;
  }, undefined);
  if (!historical) return {};
  return {
    state: 'degraded',
    reason: historical.bound.revision !== current.revision ? 'revision_changed' : 'dependencies_changed',
    historicalRef: historical.observation.ref,
  };
}

function projectTarget(target, observations, now) {
  const current = binding(target);
  const baseline = { ...current, state: target.baseline, reason: 'declared_baseline', ref: target.baselineRef };
  if (target.baseline === 'blocked' || target.baseline === 'retired') return baseline;

  const matching = observations.filter(item => JSON.stringify(item.bound) === JSON.stringify(current));
  if (matching.length === 0) return { ...baseline, ...driftFrom(observations, current) };
  const freshness = BigInt(target.maxAgeMs) * 1_000_000n;
  matching.sort((left, right) => {
    if (left.at.earliest < right.at.earliest) return -1;
    return Number(left.at.earliest > right.at.earliest);
  });
  let row = baseline;
  let lastSuccessAt;
  let acceptanceRef;
  let lastLatest;
  for (const { observation, at } of matching) {
    requireValid(lastLatest === undefined || at.earliest > lastLatest, 'ambiguous_observation_order');
    lastLatest = at.latest;
    const evidence = {
      ...current, ref: observation.ref, evidenceKind: observation.evidenceKind,
      observedAt: { earliestUtc: observation.observedAt.earliestUtc, latestUtc: observation.observedAt.latestUtc },
      durationMs: observation.durationMs, observerRef: observation.observerRef,
      limitationCodes: [...observation.limitationCodes],
    };
    if (observation.authorityRef) evidence.authorityRef = observation.authorityRef;
    if (observation.recoveryRef) evidence.recoveryRef = observation.recoveryRef;
    const asserted = target.assertionIds.every(id => observation.passedAssertions.includes(id));
    if (observation.outcome === 'success' && asserted) {
      if (lastSuccessAt === undefined || at.latest - lastSuccessAt >= freshness) acceptanceRef = undefined;
      lastSuccessAt = at.earliest;
      if (observation.kind === 'independent_acceptance' && observation.observerRef !== target.authorRef &&
          observation.candidateAuthorRef === target.authorRef) {
        acceptanceRef = observation.ref;
      }
      if (target.significant && !acceptanceRef) {
        row = { ...evidence, state: 'tested', reason: 'independent_acceptance_required' };
      } else {
        row = { ...evidence, state: 'qualified', reason: 'verified_outcome' };
        if (acceptanceRef) row.acceptanceRef = acceptanceRef;
      }
    } else {
      lastSuccessAt = undefined;
      acceptanceRef = undefined;
      switch (observation.outcome) {
        case 'blocked':
        case 'uncertain':
          row = { ...evidence, state: 'blocked', reason: observation.outcome === 'blocked' ? 'observed_blocker' : 'outcome_uncertain' };
          break;
        case 'failure':
          row = { ...evidence, state: 'degraded', reason: 'observed_failure' };
          break;
        case 'success':
          row = { ...evidence, state: 'degraded', reason: 'assertions_incomplete' };
          break;
      }
    }
  }
  if (lastSuccessAt !== undefined && now.latest - lastSuccessAt >= freshness) {
    delete row.acceptanceRef;
    row = { ...row, state: 'degraded', reason: 'evidence_expired' };
  }
  return row;
}

const comparedFields = ['revision', 'dependencies', 'state', 'reason', 'ref', 'historicalRef', 'acceptanceRef'];

function coverageSnapshot(coverage) {
  const rows = new Map();
  for (const row of coverage) {
    const bound = binding(row);
    const key = scopeKey(bound);
    requireValid(!rows.has(key) && readinessStates.includes(row.state) &&
      identifier(row.reason) && identifier(row.ref) &&
      (row.historicalRef === undefined || identifier(row.historicalRef)) &&
      (row.acceptanceRef === undefined || identifier(row.acceptanceRef)), 'invalid_coverage_row');
    const scope = Object.fromEntries(scopeFields.map(field => [field, bound[field]]));
    const summary = { revision: bound.revision, dependencies: bound.dependencies, state: row.state, reason: row.reason, ref: row.ref };
    if (row.historicalRef) summary.historicalRef = row.historicalRef;
    if (row.acceptanceRef) summary.acceptanceRef = row.acceptanceRef;
    rows.set(key, { scope, summary });
  }
  return rows;
}

function compare(previous, current) {
  requireValid(record(previous) && previous.schemaVersion === 1 &&
    previous.evidenceScope === current.evidenceScope && Array.isArray(previous.coverage), 'invalid_previous_report');
  requireValid(timeBounds(previous.asOf).latest <= timeBounds(current.asOf).latest, 'invalid_previous_time');
  const before = coverageSnapshot(previous.coverage);
  const after = coverageSnapshot(current.coverage);
  const changes = [];
  for (const key of new Set([...before.keys(), ...after.keys()])) {
    const old = before.get(key);
    const next = after.get(key);
    const from = old?.summary ?? null;
    const to = next?.summary ?? null;
    const fields = comparedFields.filter(field => JSON.stringify(from?.[field]) !== JSON.stringify(to?.[field]));
    if (fields.length > 0) changes.push({ ...(next ?? old).scope, from, to, fields });
  }
  return changes;
}

export function evaluateReadiness(input) {
  requireValid(record(input) && input.schemaVersion === 1 &&
    ['synthetic', 'local'].includes(input.evidenceScope), 'invalid_packet');
  requireValid(Array.isArray(input.targets) && Array.isArray(input.observations), 'invalid_packet');
  const now = timeBounds(input.asOf);
  const expectedKind = input.evidenceScope === 'synthetic' ? 'fixture' : 'authorized_installed';
  const receipts = new Set();
  const byScope = new Map();
  for (const observation of input.observations) {
    const bound = binding(observation);
    requireValid(identifier(observation.ref) && !receipts.has(observation.ref), 'invalid_observation_ref');
    receipts.add(observation.ref);
    requireValid(observation.evidenceKind === expectedKind &&
      (expectedKind === 'authorized_installed' ? identifier(observation.authorityRef) : observation.authorityRef === undefined),
    'evidence_scope_mismatch');
    requireValid(identifier(observation.observerRef) && ['ordinary', 'independent_acceptance'].includes(observation.kind) &&
      ['success', 'failure', 'blocked', 'uncertain'].includes(observation.outcome), 'invalid_observation');
    requireValid(uniqueIdentifiers(observation.passedAssertions) && uniqueIdentifiers(observation.limitationCodes) &&
      (observation.recoveryRef === undefined || identifier(observation.recoveryRef)) &&
      Number.isSafeInteger(observation.durationMs) && observation.durationMs >= 0, 'invalid_observation');
    if (observation.kind === 'independent_acceptance') {
      requireValid(identifier(observation.candidateAuthorRef) && identifier(observation.discoveryRef), 'invalid_acceptance');
    }
    const at = timeBounds(observation.observedAt);
    requireValid(at.latest <= now.earliest, 'observation_time_unconfirmed');
    const key = scopeKey(bound);
    const entries = byScope.get(key) ?? [];
    entries.push({ observation, bound, at });
    byScope.set(key, entries);
  }

  const targets = new Set();
  const coverage = input.targets.map(target => {
    const bound = binding(target);
    const key = scopeKey(bound);
    requireValid(!targets.has(key), 'duplicate_target');
    targets.add(key);
    requireValid(baselineStates.includes(target.baseline) && identifier(target.baselineRef) &&
      typeof target.significant === 'boolean' && identifier(target.authorRef) &&
      uniqueIdentifiers(target.assertionIds) && target.assertionIds.length > 0 &&
      Number.isSafeInteger(target.maxAgeMs) && target.maxAgeMs > 0, 'invalid_target');
    return projectTarget(target, byScope.get(key) ?? [], now);
  });
  const asOf = { earliestUtc: input.asOf.earliestUtc, latestUtc: input.asOf.latestUtc };
  const report = { schemaVersion: 1, evidenceScope: input.evidenceScope, asOf, coverage };
  const changes = input.previous === undefined ? [] : compare(input.previous, report);
  return { ...report, changes };
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    requireValid(process.argv.length === 2, 'invalid_arguments');
    let packet;
    try {
      packet = JSON.parse(readFileSync(0, 'utf8'));
    } catch {
      throw new Error('invalid_json');
    }
    console.log(JSON.stringify(evaluateReadiness(packet)));
  } catch (error) {
    console.log(JSON.stringify({ status: 'invalid_input', code: error.message }));
    process.exitCode = 2;
  }
}
