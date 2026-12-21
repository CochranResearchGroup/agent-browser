import { createHash, randomUUID } from 'node:crypto';
import {
  closeSync, fsyncSync, linkSync, lstatSync, openSync, readFileSync, readdirSync,
  unlinkSync, writeFileSync,
} from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { evaluateReadiness } from './family-readiness.mjs';

const identifier = value => typeof value === 'string' && /^[a-zA-Z0-9][a-zA-Z0-9._:/@-]{0,255}$/u.test(value);
const record = value => value !== null && typeof value === 'object' && !Array.isArray(value);

class Rejection extends Error {}
function requireValid(condition, code) {
  if (!condition) throw new Rejection(code);
}

function canonical(value) {
  if (Array.isArray(value)) return value.map(canonical);
  if (!record(value)) return value;
  return Object.fromEntries(Object.keys(value).sort().map(key => [key, canonical(value[key])]));
}

const encoded = value => JSON.stringify(canonical(value));
const digest = value => createHash('sha256').update(encoded(value)).digest('hex');

function looksLikeLocator(value) {
  return record(value) && Object.keys(value).length === 2 &&
    ['status', 'heading', 'region', 'cell', 'row', 'textbox'].includes(value.role) &&
    typeof value.name === 'string' && value.name.trim().length > 0 && value.name.length <= 200;
}

function validateProcedure(value) {
  requireValid(record(value) && identifier(value.guideRef) && typeof value.sensitive === 'boolean' &&
    identifier(value.effect) && Array.isArray(value.assertionIds), 'invalid_procedure');
}

const bindingFields = ['applicationId', 'capabilityId', 'identityId', 'methodId', 'profileRef',
  'workspaceRef', 'revision', 'dependencies'];
const binding = value => Object.fromEntries(bindingFields.map(key => [key, value[key]]));

function readiness(evidenceScope, target, asOf, observations = []) {
  try {
    const targets = target ? [target] : [];
    return evaluateReadiness({ schemaVersion: 1, evidenceScope, targets, asOf, observations }).coverage[0];
  } catch (error) {
    throw new Rejection(error.message);
  }
}

function readJournal(directory) {
  requireValid(isAbsolute(directory), 'private_directory_required');
  const info = lstatSync(directory, { throwIfNoEntry: false });
  requireValid(info?.isDirectory() && (info.mode & 0o077) === 0 &&
    info.uid === process.getuid?.(), 'private_directory_required');
  const names = readdirSync(directory).filter(name => /^\d{12}\.json$/u.test(name)).sort();
  return names.map((name, index) => {
    requireValid(name === eventName(index + 1), 'journal_gap');
    return JSON.parse(readFileSync(join(directory, name), 'utf8'));
  });
}

function eventName(sequence) {
  return `${String(sequence).padStart(12, '0')}.json`;
}

function syncDirectory(directory) {
  const fd = openSync(directory, 'r');
  try {
    fsyncSync(fd);
  } finally {
    closeSync(fd);
  }
}

function append(directory, sequence, event) {
  const temp = join(directory, `.pending-${randomUUID()}`);
  const fd = openSync(temp, 'wx', 0o600);
  try {
    try {
      writeFileSync(fd, JSON.stringify(event) + '\n');
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    // The journal slot is the compare-and-swap boundary shared by all processes.
    // Hard-link a complete record without replacing a concurrent winner.
    try {
      linkSync(temp, join(directory, eventName(sequence)));
    } catch (error) {
      if (error.code === 'EEXIST') throw new Rejection('concurrent_write');
      throw error;
    }
    syncDirectory(directory);
  } finally {
    unlinkSync(temp);
  }
}

function activeVersion(history) {
  return history.findLast(event => event.result.active);
}

function initialization(request) {
  const { evidenceScope, target, procedure } = request;
  validateProcedure(procedure);
  requireValid(record(target) && encoded(target.assertionIds) === encoded(procedure.assertionIds),
    'assertion_contract_mismatch');
  readiness(evidenceScope, target, {
    earliestUtc: '2000-01-01T00:00:00Z', latestUtc: '2000-01-01T00:00:00Z',
  }, []);
  return {
    status: 'initialized', evidenceScope, target,
    active: { head: request.operationId, revision: target.revision, procedure },
  };
}

function capture(request, initial, active) {
  const { procedure, authorRef, asOf, sourceObservation, originalOperationRef } = request;
  validateProcedure(procedure);
  requireValid(identifier(authorRef) && record(sourceObservation) &&
    ['failure', 'blocked', 'uncertain'].includes(sourceObservation.outcome), 'invalid_correction_source');
  const currentTarget = { ...initial.target, revision: active.revision };
  requireValid(encoded(binding(sourceObservation)) === encoded(binding(currentTarget)), 'source_binding_mismatch');
  readiness(initial.evidenceScope, currentTarget, asOf, [sourceObservation]);
  requireValid(sourceObservation.outcome === 'uncertain'
    ? identifier(originalOperationRef) : originalOperationRef === undefined, 'invalid_original_operation');
  const candidate = {
    parent: active.head, authorRef, procedure, capturedAt: asOf,
    source: sourceObservation, originalOperationRef, captureId: request.operationId,
    evidenceScope: initial.evidenceScope, parentDigest: digest(active.procedure),
  };
  const revision = `correction-${digest(candidate)}`;
  return { status: 'captured', candidate: { ...candidate, revision } };
}

function orderedTime(value) {
  // evaluateReadiness independently checks timestamps and their bounds first.
  const [seconds, fraction = ''] = value.slice(0, -1).split('.');
  return seconds + fraction.padEnd(9, '0');
}

function exactCandidate(revision, active, history) {
  const candidate = history.find(event => event.result.candidate?.revision === revision)?.result.candidate;
  requireValid(candidate, 'candidate_missing');
  requireValid(candidate.parent === active.head, 'candidate_parent_conflict');
  return candidate;
}

function reconciliationOf(revision, history) {
  return history.find(event => event.result.status === 'reconciled' &&
    event.result.revision === revision)?.result.receipt;
}

function reconcile(request, initial, active, history) {
  const candidate = exactCandidate(request.revision, active, history);
  const { receipt, asOf } = request;
  requireValid(candidate.originalOperationRef && record(receipt) && identifier(receipt.ref) &&
    candidate.originalOperationRef === receipt.originalOperationRef, 'reconciliation_binding_mismatch');
  requireValid(initial.evidenceScope === 'synthetic'
    ? receipt.evidenceKind === 'fixture' && receipt.authorityRef === undefined
    : receipt.evidenceKind === 'authorized_installed' && identifier(receipt.authorityRef),
  'evidence_scope_mismatch');
  requireValid(['completed', 'no_effect'].includes(receipt.outcome), 'original_operation_unreconciled');
  requireValid(!reconciliationOf(candidate.revision, history), 'already_reconciled');
  readiness(initial.evidenceScope, undefined, asOf);
  readiness(initial.evidenceScope, undefined, receipt.observedAt);
  requireValid(orderedTime(receipt.observedAt.earliestUtc) > orderedTime(candidate.capturedAt.latestUtc) &&
    orderedTime(receipt.observedAt.latestUtc) <= orderedTime(asOf.earliestUtc), 'reconciliation_time_unconfirmed');
  return { status: 'reconciled', revision: candidate.revision, receipt };
}

function promotion(request, initial, active, history) {
  const candidate = exactCandidate(request.revision, active, history);

  const { readLocator: before, ...oldContract } = active.procedure;
  const { readLocator: after, ...newContract } = candidate.procedure;
  requireValid(oldContract.sensitive === false && oldContract.effect === 'read_only' &&
    encoded(oldContract) === encoded(newContract) &&
    looksLikeLocator(before) && looksLikeLocator(after) && encoded(before) !== encoded(after),
  'explicit_review_required');

  const reconciliation = reconciliationOf(candidate.revision, history);
  requireValid(!candidate.originalOperationRef || reconciliation, 'original_operation_unreconciled');
  const target = { ...initial.target, revision: candidate.revision, authorRef: candidate.authorRef };
  const { asOf, observations, currentDependencies } = request;
  requireValid(encoded(currentDependencies) === encoded(target.dependencies), 'dependencies_changed');
  requireValid(Array.isArray(observations) && observations.length > 0 &&
    observations.every(observation => record(observation) &&
      encoded(binding(observation)) === encoded(binding(target))),
  'verification_binding_mismatch');
  const evidence = readiness(initial.evidenceScope, target, asOf, observations);
  requireValid(evidence.state === 'qualified' && evidence.reason === 'verified_outcome', evidence.reason);
  requireValid(observations.every(observation =>
    orderedTime(observation.observedAt.earliestUtc) > orderedTime(candidate.capturedAt.latestUtc)),
  'verification_predates_capture');
  requireValid(!reconciliation || observations.every(observation =>
    orderedTime(observation.observedAt.earliestUtc) > orderedTime(reconciliation.observedAt.latestUtc)),
  'verification_predates_reconciliation');
  requireValid(observations.every(observation => observation.outcome !== 'uncertain'),
    'verification_operation_uncertain');
  return {
    status: 'promoted', evidenceScope: initial.evidenceScope, evidence, observations,
    ...(reconciliation ? { reconciliationRef: reconciliation.ref } : {}),
    active: { head: request.operationId, revision: candidate.revision, procedure: candidate.procedure },
    previous: active,
  };
}

function rollback(request, current) {
  requireValid(current.status === 'promoted', 'rollback_unavailable');
  return {
    status: 'rolled_back',
    active: { ...current.previous, head: request.operationId },
    previous: current.active,
  };
}

/** Apply one owner-scoped correction request without executing any workflow. */
export function runCorrection(directory, request) {
  requireValid(record(request) && request.retry === undefined, 'invalid_request');
  const history = readJournal(directory);
  const current = activeVersion(history)?.result;
  const initial = history[0]?.result;
  if (request.action === 'inspect') {
    return {
      status: 'inspected', active: current?.active ?? null,
      binding: current ? binding({ ...initial.target, revision: current.active.revision }) : null,
      evidenceScope: initial?.evidenceScope ?? null,
    };
  }
  requireValid(identifier(request.operationId), 'invalid_operation_id');
  const original = history.find(event => event.operationId === request.operationId);
  if (request.action === 'lookup') {
    return original ? { status: 'observed', result: original.result } : { status: 'not_observed' };
  }
  const fingerprint = digest(request);
  if (original) {
    requireValid(original.fingerprint === fingerprint, 'operation_conflict');
    return original.result;
  }

  let result;
  if (request.action === 'initialize') {
    requireValid(history.length === 0, 'already_initialized');
    result = initialization(request);
  } else {
    requireValid(current, 'not_initialized');
    requireValid(request.expectedHead === current.active.head, 'revision_conflict');
    switch (request.action) {
      case 'capture':
        result = capture(request, initial, current.active);
        break;
      case 'reconcile':
        result = reconcile(request, initial, current.active, history);
        break;
      case 'promote':
        result = promotion(request, initial, current.active, history);
        break;
      case 'rollback':
        result = rollback(request, current);
        break;
      default:
        throw new Rejection('unknown_action');
    }
  }
  append(directory, history.length + 1, { operationId: request.operationId, fingerprint, result });
  return result;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    requireValid(process.argv.length === 3, 'invalid_arguments');
    let request;
    try {
      request = JSON.parse(readFileSync(0, 'utf8'));
    } catch {
      throw new Rejection('invalid_json');
    }
    console.log(JSON.stringify(runCorrection(process.argv[2], request)));
  } catch (error) {
    console.log(JSON.stringify({
      status: 'refused', code: error instanceof Rejection ? error.message : 'journal_io_failed',
    }));
    process.exitCode = 2;
  }
}
