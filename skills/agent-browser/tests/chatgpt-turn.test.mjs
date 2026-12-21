import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const skill = new URL('../', import.meta.url);
const context = {
  identityId: 'chatgpt.sample-team',
  profileRef: 'fixture:profiles/chatgpt-sample-team',
  taskRef: 'fixture:tasks/chatgpt-task',
  tabRef: 'fixture:tabs/chatgpt-tab',
};
const operation = {
  ...context,
  operationRef: 'fixture:operations/one-send',
  model: 'Sample Model',
  prompt: 'Name two primary colors.',
};
const turns = {
  conversationRef: 'fixture:conversations/color-question',
  userTurnRef: 'fixture:turns/color-question',
  assistantTurnRef: 'fixture:turns/color-answer',
  assistantReplyTo: 'fixture:turns/color-question',
  userMatchCount: 1,
  terminalControls: true,
  interrupted: false,
  prompt: operation.prompt,
  response: 'Red and blue.',
  generation: 'complete',
  model: operation.model,
};

function invoke(entry, args = [], input) {
  const result = spawnSync(process.execPath, [entry, ...args], {
    cwd: skill,
    encoding: 'utf8',
    input,
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return JSON.parse(result.stdout);
}

function discover() {
  return invoke('scripts/discover-family.mjs', [
    '--catalog', 'templates/chatgpt.synthetic.json', '--', 'Start a new conversation in ChatGPT',
  ]);
}

function fixture(discovery = discover()) {
  return {
    discovery,
    operation,
    initial: { ...context, page: 'new_chat', composer: 'empty', selectedModel: operation.model, draft: operation.prompt },
    attempt: { operationRef: operation.operationRef, acknowledgment: 'received' },
    observation: { ...context, ...turns, evidenceRef: 'fixture:evidence/observed' },
    readback: { ...context, ...turns, evidenceRef: 'fixture:evidence/readback' },
  };
}

function assess(input) {
  return invoke('scripts/chatgpt-turn.mjs', [], JSON.stringify(input));
}

// Public seams are the ordinary discovery result and the fixture assessor's JSON verdict.
test('natural-language discovery leads to a verified synthetic turn in the selected workspace', () => {
  const discovery = discover();
  assert.equal(discovery.status, 'matched');
  assert.equal(discovery.capability.id, 'chatgpt.turn');
  assert.equal(discovery.nextAction, 'inspect_fixture');
  assert.equal(discovery.readiness.every(({ state }) => state === 'documented'), true);
  assert.match(readFileSync(new URL(discovery.guides[0].ref, skill), 'utf8'), /^# .*ChatGPT/m);

  assert.deepEqual(assess(fixture(discovery)), {
    evidenceScope: 'synthetic',
    status: 'complete',
    operationRef: 'fixture:operations/one-send',
    conversationRef: 'fixture:conversations/color-question',
    assistantTurnRef: 'fixture:turns/color-answer',
    model: 'Sample Model',
    nextAction: 'collect_fixture_response',
    retryAllowed: false,
  });
});

test('workspace drift, an existing conversation and a wrong model fail before Send', () => {
  const input = fixture();
  for (const change of [
    { identityId: 'chatgpt.sample-personal' },
    { page: 'existing_chat' },
    { selectedModel: 'Different Model' },
    { draft: 'A different question' },
  ]) {
    const result = assess({ ...input, initial: { ...input.initial, ...change }, attempt: undefined });
    assert.equal(result.status, 'precondition_failed');
    assert.equal(result.retryAllowed, false);
  }
});

test('a lost Send receipt stays unknown until a unique original prompt is observed', () => {
  const input = fixture();
  input.attempt.acknowledgment = 'lost';
  for (const observation of [
    undefined,
    { ...input.observation, tabRef: 'fixture:tabs/wrong-tab' },
    { ...input.observation, userMatchCount: 2 },
    { ...input.observation, prompt: 'An older prompt' },
  ]) {
    assert.deepEqual(assess({ ...input, observation }), {
      evidenceScope: 'synthetic',
      status: 'submission_unknown',
      operationRef: 'fixture:operations/one-send',
      nextAction: 'reconcile_original_operation',
      retryAllowed: false,
    });
  }
  const recovered = assess(input);
  assert.equal(recovered.status, 'complete');
  assert.equal(recovered.operationRef, input.operation.operationRef);
  assert.equal(recovered.retryAllowed, false);
});

test('visible text and a quiet but interrupted response are incomplete', () => {
  const input = fixture();
  for (const change of [
    { generation: 'streaming', response: 'Red and' },
    { generation: 'complete', terminalControls: false },
    { generation: 'complete', interrupted: true },
    { assistantReplyTo: 'fixture:turns/old-question' },
    { model: 'Different Model' },
  ]) {
    const result = assess({ ...input, observation: { ...input.observation, ...change } });
    assert.equal(result.status, 'incomplete');
    assert.equal(result.conversationRef, 'fixture:conversations/color-question');
    assert.equal(result.retryAllowed, false);
    assert.equal(Object.hasOwn(result, 'response'), false);
  }
});

test('completion requires separate matching readback of the original conversation and text', () => {
  const input = fixture();
  for (const readback of [
    undefined,
    input.observation,
    { ...input.readback, conversationRef: 'fixture:conversations/wrong-chat' },
    { ...input.readback, assistantTurnRef: 'fixture:turns/wrong-answer' },
    { ...input.readback, response: 'Red and' },
  ]) {
    const result = assess({ ...input, readback });
    assert.equal(result.status, 'readback_unverified');
    assert.equal(result.conversationRef, 'fixture:conversations/color-question');
    assert.equal(result.retryAllowed, false);
  }
});
