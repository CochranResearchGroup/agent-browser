import { readFileSync } from 'node:fs';

const contextFields = ['identityId', 'profileRef', 'taskRef', 'tabRef'];
const turnFields = ['conversationRef', 'userTurnRef', 'assistantTurnRef', 'response', 'model'];

function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function matchesContext(observation, operation) {
  return contextFields.every((field) => observation?.[field] === operation[field]);
}

function confirmsUserTurn(observation, operation) {
  return matchesContext(observation, operation) &&
    nonempty(observation.evidenceRef) && nonempty(observation.conversationRef) &&
    nonempty(observation.userTurnRef) && observation.userMatchCount === 1 &&
    observation.prompt === operation.prompt;
}

function confirmsFinalTurn(observation, operation) {
  return confirmsUserTurn(observation, operation) &&
    nonempty(observation.assistantTurnRef) && nonempty(observation.response) &&
    observation.assistantReplyTo === observation.userTurnRef &&
    observation.model === operation.model &&
    observation.generation === 'complete' && observation.terminalControls === true &&
    observation.interrupted === false;
}

/** Evaluate supplied synthetic evidence. This helper performs no browser actions. */
function assess(input) {
  const { discovery, operation, initial, attempt, observation, readback } = input ?? {};
  const result = { evidenceScope: 'synthetic', retryAllowed: false };
  if (discovery?.evidenceScope !== 'synthetic' || discovery.status !== 'matched' ||
      discovery.application?.id !== 'chatgpt' || discovery.capability?.id !== 'chatgpt.turn' ||
      ![...contextFields, 'operationRef', 'model', 'prompt'].every((field) => nonempty(operation?.[field])) ||
      !Array.isArray(discovery.identities) || !discovery.identities.some((identity) =>
        identity?.id === operation.identityId && identity.profileRef === operation.profileRef)) {
    return { ...result, status: 'invalid_fixture', nextAction: 'review_fixture' };
  }

  result.operationRef = operation.operationRef;
  if (!matchesContext(initial, operation) || initial.page !== 'new_chat' ||
      initial.composer !== 'empty' || initial.selectedModel !== operation.model ||
      initial.draft !== operation.prompt) {
    return { ...result, status: 'precondition_failed', nextAction: 'inspect_original_fixture' };
  }

  if (attempt?.operationRef !== operation.operationRef || !confirmsUserTurn(observation, operation)) {
    return { ...result, status: 'submission_unknown', nextAction: 'reconcile_original_operation' };
  }

  result.conversationRef = observation.conversationRef;
  if (!confirmsFinalTurn(observation, operation)) {
    return { ...result, status: 'incomplete', nextAction: 'inspect_original_turn' };
  }

  if (!confirmsFinalTurn(readback, operation) || readback.evidenceRef === observation.evidenceRef ||
      !turnFields.every((field) => readback[field] === observation[field])) {
    return { ...result, status: 'readback_unverified', nextAction: 'inspect_original_turn' };
  }

  return {
    ...result,
    status: 'complete',
    assistantTurnRef: readback.assistantTurnRef,
    model: readback.model,
    nextAction: 'collect_fixture_response',
  };
}

let input;
try {
  input = JSON.parse(readFileSync(0, 'utf8'));
} catch {
  // The verdict intentionally excludes input and parser diagnostics.
}
const result = assess(input);
console.log(JSON.stringify(result));
if (result.status === 'invalid_fixture') process.exitCode = 2;
