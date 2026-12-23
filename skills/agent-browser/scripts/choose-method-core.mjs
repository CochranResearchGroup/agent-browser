const kinds = ['browser', 'skill', 'asba', 'api', 'mcp'];
const criteria = ['reliability', 'fidelity', 'cost', 'time', 'recoverability'];

export function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function uniqueBy(records, key, valid) {
  return Array.isArray(records) && records.every((record) =>
    record && nonempty(record[key]) && valid(record)) &&
    new Set(records.map((record) => record[key])).size === records.length;
}

export function validDiscovery(discovery, identityId) {
  return ['synthetic', 'local'].includes(discovery.evidenceScope) &&
    nonempty(discovery.application?.id) && nonempty(discovery.capability?.id) &&
    uniqueBy(discovery.identities, 'id', () => true) &&
    uniqueBy(discovery.methods, 'id', ({ kind, ref }) => kinds.includes(kind) && nonempty(ref)) &&
    Array.isArray(discovery.readiness) && discovery.readiness.every((entry) =>
      entry && nonempty(entry.identityId) && nonempty(entry.methodId) &&
      nonempty(entry.state) && nonempty(entry.ref)) &&
    uniqueBy(discovery.readiness.filter((entry) => entry.identityId === identityId),
      'methodId', () => true);
}

export function validAssessment(assessment, discovery, identityId) {
  return assessment?.schemaVersion === 1 && assessment.evidenceScope === discovery.evidenceScope &&
    assessment.applicationId === discovery.application.id &&
    assessment.capabilityId === discovery.capability.id && assessment.identityId === identityId &&
    (assessment.requiredExperience === undefined || nonempty(assessment.requiredExperience)) &&
    (assessment.requiredMethodId === undefined || nonempty(assessment.requiredMethodId)) &&
    (assessment.requiredMethodKind === undefined || kinds.includes(assessment.requiredMethodKind)) &&
    uniqueBy(assessment.methods, 'methodId', (entry) =>
      discovery.methods.some(({ id }) => id === entry.methodId) && nonempty(entry.ref) &&
      Array.isArray(entry.experiences) && entry.experiences.every(nonempty) &&
      criteria.every((criterion) => {
        const score = entry.scores?.[criterion];
        return Number.isInteger(score) && score >= 1 && score <= 5;
      }));
}

function compareScores(left, right) {
  for (const criterion of criteria) {
    const difference = right.scores[criterion] - left.scores[criterion];
    if (difference !== 0) return difference;
  }
  return 0;
}

/** Recommend from declared evidence for the selected identity without executing a method. */
export function choose(discovery, identityId, assessment) {
  const ranked = [];
  const excluded = [];
  for (const { id: methodId, kind, ref: methodRef } of discovery.methods) {
    const evidence = discovery.readiness.find((entry) =>
      entry.identityId === identityId && entry.methodId === methodId);
    const route = assessment.methods.find((entry) => entry.methodId === methodId);
    const reasons = [];
    if (assessment.requiredMethodId && methodId !== assessment.requiredMethodId) {
      reasons.push('explicit_method_mismatch');
    }
    if (assessment.requiredMethodKind && kind !== assessment.requiredMethodKind) {
      reasons.push('explicit_kind_mismatch');
    }
    if (!route) {
      reasons.push('assessment_missing');
    } else {
      if (assessment.requiredExperience && !route.experiences.includes(assessment.requiredExperience)) {
        reasons.push('experience_mismatch');
      }
      if (route.availability !== 'available') reasons.push('unavailable');
      if (route.access !== 'allowed') reasons.push('access_restricted');
      if (route.authorization !== 'allowed') reasons.push('authorization_denied');
      if (route.dataBoundary !== 'allowed') reasons.push('data_boundary_restricted');
      if (route.constraints !== 'satisfied') reasons.push('constraints_unsatisfied');
    }
    if (!['tested', 'qualified'].includes(evidence?.state)) reasons.push('readiness_unverified');

    const option = {
      methodId, kind, methodRef, readiness: evidence?.state, readinessRef: evidence?.ref,
      assessmentRef: route?.ref,
    };
    if (reasons.length) excluded.push({ ...option, reasons });
    else {
      const scores = Object.fromEntries(criteria.map((criterion) => [criterion, route.scores[criterion]]));
      ranked.push({ ...option, scores });
    }
  }

  ranked.sort((left, right) => compareScores(left, right) ||
    left.methodId.localeCompare(right.methodId, 'en'));
  const result = {
    evidenceScope: discovery.evidenceScope,
    applicationId: discovery.application.id,
    capabilityId: discovery.capability.id,
    identityId,
    rankOrder: criteria,
    ranked,
    excluded,
  };
  const [first, second] = ranked;
  if (!first) return { ...result, status: 'no_eligible_method', nextAction: 'review_exclusions' };
  if (second && compareScores(first, second) === 0) {
    return { ...result, status: 'ambiguous_method', nextAction: 'clarify_method' };
  }
  return {
    ...result,
    status: 'selected',
    selectedMethodId: first.methodId,
    selectionReason: second ? {
      criterion: criteria.find((key) => first.scores[key] !== second.scores[key]),
      comparedTo: second.methodId,
    } : { criterion: 'only_eligible_method' },
    nextAction: discovery.evidenceScope === 'synthetic' ? 'inspect_fixture' : 'verify_authorities',
  };
}
