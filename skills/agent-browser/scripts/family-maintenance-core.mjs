// Browser-safe report and schedule validation. I/O stays in the CLI adapter.

const scopeFields = ['applicationId', 'capabilityId', 'identityId', 'methodId', 'profileRef', 'workspaceRef'];
const estimateFields = ['demand', 'interventions', 'cost', 'benefit'];
const checkKinds = ['passive', 'reversible', 'paid', 'persistent', 'external', 'sensitive'];
const safeCode = /^[a-z][a-z0-9-]{0,63}$/;
const actions = {
  observed_failure: 'inspect_failed_assertions',
  observed_blocker: 'inspect_access_or_dependency',
  outcome_uncertain: 'reconcile_original_operation',
  assertions_incomplete: 'review_required_assertions',
  evidence_expired: 'request_fresh_scoped_verification',
  revision_changed: 'verify_current_procedure',
  dependencies_changed: 'verify_current_dependencies',
  independent_acceptance_required: 'request_independent_acceptance',
  discovered: 'document_procedure',
  documented: 'request_scoped_verification',
  blocked: 'inspect_declared_blocker',
  removed: 'review_target_retirement',
};

function requireValid(condition, code) {
  if (!condition) throw new Error(code);
}

function object(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function code(value) {
  return typeof value === 'string' && safeCode.test(value);
}

function scopeKey(value) {
  return JSON.stringify(scopeFields.map(field => value?.[field]));
}

function bindingKey(value) {
  if (!object(value) || !object(value.dependencies) ||
      !scopeFields.every(field => typeof value[field] === 'string' ||
        (field === 'profileRef' && value[field] === null)) || typeof value.revision !== 'string') {
    return null;
  }
  return JSON.stringify([scopeKey(value), value.revision, Object.entries(value.dependencies).sort()]);
}

function backlogItem(check, row, observations, target) {
  const failureKind = row?.reason === 'declared_baseline' ? row.state : (row?.reason ?? 'removed');
  const nextAction = actions[failureKind];
  if (nextAction === undefined) return null;
  const failures = observations.filter(observation =>
    bindingKey(observation) === bindingKey(row) &&
    (observation.outcome !== 'success' ||
      !target.assertionIds.every(assertion => observation.passedAssertions.includes(assertion))),
  ).length;
  return { owner: check.owner, failureKind, nextAction, failures };
}

/** Evaluate private readiness inputs and return only redacted maintenance findings. */
export function evaluateMaintenance(input, evaluateReadiness) {
  const { readiness, checks, authorization, schedule } = input ?? {};
  requireValid(object(readiness) && Array.isArray(readiness.targets) &&
    Array.isArray(readiness.observations) && Array.isArray(checks), 'invalid_request');
  if (readiness.previous !== undefined) {
    requireValid(object(readiness.previous) && Array.isArray(readiness.previous.coverage), 'invalid_previous_report');
  }
  const ids = new Set();
  const scopes = new Set();
  for (const check of checks) {
    requireValid(object(check) && code(check.id) && code(check.owner) &&
      checkKinds.includes(check.kind) && bindingKey(check.scope) !== null &&
      Object.keys(check).every(key => ['id', 'owner', 'kind', 'scope', ...estimateFields].includes(key)) &&
      estimateFields.every(key => Number.isInteger(check[key]) && check[key] >= 0 && check[key] <= 5) &&
      !ids.has(check.id) && !scopes.has(scopeKey(check.scope)), 'invalid_check');
    ids.add(check.id);
    scopes.add(scopeKey(check.scope));
  }
  let approved = new Set();
  if (authorization !== undefined) {
    requireValid(readiness.evidenceScope === 'local' && object(authorization) &&
      authorization.kind === 'passive' && typeof authorization.ref === 'string' &&
      authorization.ref.trim().length > 0 && Array.isArray(authorization.bindings) &&
      authorization.bindings.every(binding => bindingKey(binding) !== null), 'invalid_authorization');
    approved = new Set(authorization.bindings.map(bindingKey));
  }

  const configured = schedule === undefined ? null : validateMaintenanceSchedule(schedule);
  const scheduled = new Set(configured?.checkIds);
  requireValid([...scheduled].every(id => ids.has(id)), 'unknown_scheduled_check');
  const selected = new Set();
  const outcomes = new Map();
  const targets = new Map(readiness.targets.map(target => [scopeKey(target), target]));
  const priorRows = new Map((readiness.previous?.coverage ?? []).map(row => [scopeKey(row), row]));
  for (const check of checks) {
    if (configured && (!configured.enabled || !scheduled.has(check.id))) {
      outcomes.set(check.id, { id: check.id, status: 'not_scheduled' });
      continue;
    }
    const key = scopeKey(check.scope);
    const binding = bindingKey(check.scope);
    let refusal;
    if (check.kind !== 'passive') refusal = 'active_check_requires_separate_authorization';
    else if (readiness.evidenceScope === 'local' && !approved.has(binding)) refusal = 'passive_authorization_required';
    else if (bindingKey(targets.get(key) ?? priorRows.get(key)) !== binding) refusal = 'check_binding_mismatch';
    if (refusal) {
      outcomes.set(check.id, { id: check.id, status: 'refused', reason: refusal });
    } else {
      selected.add(key);
    }
  }

  const inScope = row => selected.has(scopeKey(row));
  const observations = readiness.observations.filter(inScope);
  const previous = readiness.previous && {
    ...readiness.previous, coverage: readiness.previous.coverage.filter(inScope),
  };
  const coverage = evaluateReadiness({
    ...readiness, targets: readiness.targets.filter(inScope), observations, previous,
  });
  const rows = new Map(coverage.coverage.map(row => [scopeKey(row), row]));
  const changes = new Map(coverage.changes.map(change => [scopeKey(change), change]));
  const groups = new Map();

  for (const check of checks) {
    if (outcomes.has(check.id)) continue;
    const key = scopeKey(check.scope);
    const row = rows.get(key);
    const change = changes.get(key);
    const outcome = { id: check.id, status: 'checked', state: row?.state ?? 'removed', reason: row?.reason ?? 'target_removed' };
    if (row?.evidenceKind) {
      outcome.evidenceKind = row.evidenceKind;
      outcome.durationMs = row.durationMs;
      outcome.limitationCount = row.limitationCodes.length;
    }
    if (change) outcome.change = { from: change.from?.state ?? null, to: change.to?.state ?? null, fields: change.fields };
    outcomes.set(check.id, outcome);
    const item = backlogItem(check, row, observations, targets.get(key));
    if (!item) continue;
    const groupKey = JSON.stringify([item.owner, item.failureKind]);
    const group = groups.get(groupKey) ?? {
      owner: item.owner, failureKind: item.failureKind, checkIds: [],
      demand: 0, failures: 0, interventions: 0, cost: 0, benefit: 0, score: 0, nextAction: item.nextAction,
    };
    group.checkIds.push(check.id);
    for (const field of estimateFields) group[field] += check[field];
    group.failures += item.failures;
    group.score += check.demand + Math.min(item.failures, 5) + check.interventions + check.benefit - check.cost;
    groups.set(groupKey, group);
  }

  for (const group of groups.values()) group.checkIds.sort();
  const backlog = [...groups.values()].sort((left, right) =>
    right.score - left.score || left.owner.localeCompare(right.owner) || left.failureKind.localeCompare(right.failureKind));
  return {
    schemaVersion: 1, evidenceScope: coverage.evidenceScope, asOf: coverage.asOf,
    checks: checks.map(check => outcomes.get(check.id)), backlog, comparedToPrevious: previous !== undefined,
    dispatch: 'requires_separate_authorization',
    limitations: ['recorded_readiness_only', 'active_checks_outside_scope'],
  };
}

/** Normalize a passive schedule configuration before any local write. */
export function validateMaintenanceSchedule(value) {
  requireValid(object(value) && Object.keys(value).length === 3 &&
    typeof value.enabled === 'boolean' && Number.isSafeInteger(value.intervalMinutes) &&
    value.intervalMinutes >= 1 && value.intervalMinutes <= 525_600 &&
    Array.isArray(value.checkIds) && value.checkIds.every(code) &&
    new Set(value.checkIds).size === value.checkIds.length &&
    (!value.enabled || value.checkIds.length > 0), 'invalid_schedule');
  return { enabled: value.enabled, intervalMinutes: value.intervalMinutes, checkIds: [...value.checkIds].sort() };
}
