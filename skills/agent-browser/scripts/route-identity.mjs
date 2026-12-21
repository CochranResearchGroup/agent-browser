import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function normalize(value) {
  return value.normalize('NFKC').trim().toLowerCase();
}

function validDiscovery(discovery) {
  return ['synthetic', 'local'].includes(discovery?.evidenceScope) &&
    discovery.status === 'matched' && nonempty(discovery.application?.id) &&
    Array.isArray(discovery.identities) && discovery.identities.every((identity) =>
      nonempty(identity?.id) && nonempty(identity.label) && nonempty(identity.ref) &&
      (identity.profileRef === undefined || nonempty(identity.profileRef))) &&
    new Set(discovery.identities.map(({ id }) => id)).size === discovery.identities.length &&
    new Set(discovery.identities.map(({ ref }) => ref)).size === discovery.identities.length;
}

function validBindings(records, key, requireUnique) {
  return Array.isArray(records) && records.every((record) =>
    nonempty(record?.[key]) && nonempty(record.identityId)) &&
    (!requireUnique || new Set(records.map((record) => record[key])).size === records.length);
}

function loadPreferences(path, scope, applicationId) {
  if (path === undefined) return {};
  const settings = JSON.parse(readFileSync(path, 'utf8'));
  if (settings?.schemaVersion !== 1 || settings.scope !== scope ||
      !Array.isArray(settings.applications) || !settings.applications.every((entry) =>
        nonempty(entry?.applicationId) && validBindings(entry.aliases ?? [], 'name', false) &&
        validBindings(entry.projects ?? [], 'projectId', true) &&
        (entry.preferredIdentityId === undefined || nonempty(entry.preferredIdentityId))) ||
      new Set(settings.applications.map((entry) => entry.applicationId)).size !== settings.applications.length) {
    throw new Error('invalid settings');
  }
  return settings.applications.find((entry) => entry.applicationId === applicationId) ?? {};
}

function identityRequest({ explicit, project }, preferences, identities) {
  if (explicit !== undefined) {
    const selector = normalize(explicit);
    const aliases = (preferences.aliases ?? []).filter(({ name }) => normalize(name) === selector);
    const matches = identities.filter(({ id, label }) => [id, label].some((value) =>
      normalize(value) === selector));
    return { source: 'explicit', ids: new Set([
      ...matches.map(({ id }) => id), ...aliases.map(({ identityId }) => identityId),
    ]) };
  }
  const projectBinding = (preferences.projects ?? []).find(({ projectId }) => projectId === project);
  if (projectBinding) return { source: 'project', ids: new Set([projectBinding.identityId]) };
  if (preferences.preferredIdentityId !== undefined) {
    return { source: 'preferred', ids: new Set([preferences.preferredIdentityId]) };
  }
  return { source: 'sole_candidate', ids: new Set(identities.map(({ id }) => id)) };
}

/** Resolve a workspace-specific identity from family discovery before inspecting a browser. */
function selectIdentity(request, preferences) {
  const { discovery } = request;
  const { evidenceScope, application, identities } = discovery;
  const context = { evidenceScope, applicationId: application.id };
  const { ids, source } = identityRequest(request, preferences, identities);
  if (ids.size > 1) {
    return { status: 'ambiguous_identity', ...context, source,
      candidateIds: [...ids], nextAction: 'clarify_identity' };
  }
  const [id] = ids;
  const candidate = identities.find((entry) => entry.id === id);
  if (candidate === undefined) {
    return { status: 'identity_unavailable', ...context, source,
      ...(id === undefined ? {} : { identity: { id } }), nextAction: 'review_identity_binding' };
  }
  const { ref, profileRef } = candidate;
  const selection = { ...context, identity: { id, ref, profileRef }, source };
  if (!profileRef) {
    return { status: 'identity_unavailable', ...selection, nextAction: 'review_profile_binding' };
  }
  return { status: 'selected', ...selection, nextAction: 'observe_workspace' };
}

function correctionAllowed(correction, observation, identity) {
  const { applicationId, taskRef, profileRef, identityRef, evidenceRef } = observation;
  return correction?.action === 'switch_workspace' && correction.authorized === true &&
    correction.applicationId === applicationId && correction.taskRef === taskRef &&
    correction.profileRef === profileRef && correction.observedEvidenceRef === evidenceRef &&
    correction.fromIdentityRef === identityRef && correction.toIdentityRef === identity.ref &&
    correction.peerImpact === 'none' && nonempty(correction.coordinationRef) &&
    (correction.switchScope === 'task' ||
      (correction.switchScope === 'shared' && correction.exclusiveAccess === true));
}

/** Check caller-supplied owner observations before offering a workspace-scoped next action. */
function verifyWorkspace(selection, { taskRef, observation, correction }) {
  if (selection.status !== 'selected' || (observation === undefined && correction === undefined)) {
    return selection;
  }
  if (!nonempty(taskRef) || observation?.taskRef !== taskRef ||
      observation.applicationId !== selection.applicationId ||
      observation.evidenceScope !== selection.evidenceScope ||
      observation.profileRef !== selection.identity.profileRef ||
      !nonempty(observation.identityRef) || !nonempty(observation.evidenceRef)) {
    return { ...selection, status: 'workspace_unverified', nextAction: 'observe_workspace' };
  }
  const observed = { ...selection, workspaceEvidenceRef: observation.evidenceRef };
  if (observation.identityRef === selection.identity.ref) {
    if (observation.evidenceRef === correction?.observedEvidenceRef) {
      return { ...observed, status: 'workspace_unverified', nextAction: 'observe_workspace' };
    }
    return { ...observed, status: 'verified',
      nextAction: selection.evidenceScope === 'synthetic' ? 'inspect_fixture' : 'continue_identity_scoped' };
  }
  if (correction === undefined) {
    return { ...observed, status: 'workspace_mismatch', nextAction: 'review_workspace_mismatch' };
  }
  if (!correctionAllowed(correction, observation, selection.identity)) {
    return { ...observed, status: 'correction_refused', nextAction: 'preserve_peer_work' };
  }
  return { ...observed, status: 'correction_allowed', nextAction:
    selection.evidenceScope === 'synthetic' ? 'simulate_switch_then_observe' : 'switch_workspace_then_observe' };
}

function run(args) {
  let request;
  let values;
  try {
    ({ values } = parseArgs({ args, options: {
      help: { type: 'boolean' }, settings: { type: 'string' },
    } }));
    if (values.help) return null;
    request = JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }
  if (!validDiscovery(request?.discovery) ||
      [request.explicit, request.project, request.taskRef].some((value) =>
        value !== undefined && !nonempty(value))) {
    return { status: 'invalid_request', nextAction: 'review_discovery_and_request' };
  }
  const { evidenceScope, application } = request.discovery;
  let preferences;
  try {
    preferences = loadPreferences(values.settings, evidenceScope, application.id);
  } catch {
    return { status: 'invalid_settings', evidenceScope, nextAction: 'review_private_settings' };
  }
  return verifyWorkspace(selectIdentity(request, preferences), request);
}

const result = run(process.argv.slice(2));
if (result === null) {
  console.log('Usage: node route-identity.mjs [--settings <file>] < request.json');
} else {
  console.log(JSON.stringify(result));
  if (['invalid_request', 'invalid_settings'].includes(result.status)) process.exitCode = 2;
}
