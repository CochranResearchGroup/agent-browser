import { readFileSync } from 'node:fs';

const identityFields = ['identityId', 'profileRef', 'workspace'];
const bindingFields = [...identityFields, 'taskRef', 'tabRef'];
const turnFields = ['conversationRef', 'userTurnRef', 'assistantTurnRef', 'response', 'actualReplyModel'];

function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function matches(candidate, expected, fields) {
  return fields.every((field) => candidate?.[field] === expected[field]);
}

function confirmsUserTurn(observation, binding, operation) {
  return matches(observation, binding, bindingFields) &&
    nonempty(observation?.evidenceRef) && nonempty(observation.conversationRef) &&
    (!operation.conversationRef || observation.conversationRef === operation.conversationRef) &&
    nonempty(observation.userTurnRef) && observation.userMatchCount === 1 &&
    observation.prompt === operation.prompt;
}

function confirmsFinalTurn(observation, binding, operation) {
  return confirmsUserTurn(observation, binding, operation) &&
    nonempty(observation.assistantTurnRef) && nonempty(observation.response) &&
    observation.assistantReplyTo === observation.userTurnRef &&
    observation.outputKind === 'standard_response' &&
    observation.generation === 'complete' && observation.terminalControls === true &&
    observation.interrupted === false &&
    (!operation.requiredActualReplyModel || observation.actualReplyModel === operation.requiredActualReplyModel);
}

function confirmsHistory(lookup, binding, operation) {
  return matches(lookup, binding, identityFields) &&
    nonempty(lookup.taskRef) && nonempty(lookup.tabRef) &&
    lookup.operationRef === operation.operationRef && lookup.verifiedIdentity === true &&
    nonempty(operation.conversationRef) && Array.isArray(lookup.matches) &&
    lookup.matches.length === 1 && lookup.matches[0]?.conversationRef === operation.conversationRef;
}

/** Adjudicate supplied synthetic observations without using a browser or dispatching input. */
function assess(input) {
  const { binding, operation, journal, lookup, observation, readback } = input ?? {};
  const result = { evidenceScope: 'synthetic', retryAllowed: false };
  if (input?.evidenceScope !== 'synthetic' ||
      !bindingFields.every((field) => nonempty(binding?.[field])) ||
      !['operationRef', 'prompt', 'selectedModel'].every((field) => nonempty(operation?.[field]))) {
    return { ...result, status: 'invalid_fixture' };
  }

  if (!matches(journal, binding, bindingFields) || journal.operationRef !== operation.operationRef) {
    return { ...result, status: 'submission_unknown' };
  }

  if (lookup !== undefined && !confirmsHistory(lookup, binding, operation)) {
    return { ...result, status: 'history_unverified' };
  }
  const observedBinding = lookup ?? binding;

  if (journal.state === 'not_dispatched') {
    if (matches(observation, binding, bindingFields) &&
        observation.state === 'draft_only' && !operation.conversationRef && !readback) {
      return { ...result, status: 'not_dispatched' };
    }
    return { ...result, status: 'submission_unknown' };
  }

  if (!confirmsUserTurn(observation, observedBinding, operation)) {
    return { ...result, status: 'submission_unknown' };
  }
  if (!confirmsFinalTurn(observation, observedBinding, operation)) {
    return { ...result, status: 'incomplete' };
  }
  if (!confirmsFinalTurn(readback, observedBinding, operation) ||
      readback.evidenceRef === observation.evidenceRef || !matches(readback, observation, turnFields)) {
    return { ...result, status: 'readback_unverified' };
  }

  return {
    ...result,
    status: 'recovered',
    attribution: {
      operationRef: operation.operationRef,
      identityId: binding.identityId,
      workspace: binding.workspace,
      conversationRef: readback.conversationRef,
      userTurnRef: readback.userTurnRef,
      assistantTurnRef: readback.assistantTurnRef,
      selectedModel: operation.selectedModel,
      actualReplyModel: readback.actualReplyModel ?? null,
      outputKind: readback.outputKind,
    },
  };
}

let input;
try {
  input = JSON.parse(readFileSync(0, 'utf8'));
} catch {
  // Do not echo private input or parser diagnostics.
}
const result = assess(input);
console.log(JSON.stringify(result));
if (result.status === 'invalid_fixture') process.exitCode = 2;
