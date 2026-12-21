import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const skill = new URL('../', import.meta.url);
const fixture = () => JSON.parse(readFileSync(new URL('templates/chatgpt-recovery.synthetic.json', skill)));

function assess(input) {
  const run = spawnSync(process.execPath, ['scripts/chatgpt-recovery.mjs'], {
    cwd: skill, input: JSON.stringify(input), encoding: 'utf8',
  });
  assert.equal(run.status, 0, run.stderr || run.stdout);
  const result = JSON.parse(run.stdout);
  assert.equal(result.retryAllowed, false);
  assert.equal(result.evidenceScope, 'synthetic');
  assert.equal(Object.hasOwn(result, 'response'), false);
  return result;
}

test('lost acknowledgment before dispatch leaves a proven unsent operation without retry authority', () => {
  const input = fixture();
  input.journal.state = 'not_dispatched';
  delete input.operation.conversationRef;
  input.observation = { ...input.binding, state: 'draft_only' };
  delete input.readback;
  assert.equal(assess(input).status, 'not_dispatched');
  input.journal.state = 'not_found';
  assert.equal(assess(input).status, 'submission_unknown');
});

test('lost acknowledgment after Send recovers the unique terminal standard response', () => {
  const input = fixture();
  const result = assess(input);
  assert.deepEqual(result.attribution, {
    operationRef: input.operation.operationRef,
    identityId: input.binding.identityId,
    workspace: input.binding.workspace,
    conversationRef: input.observation.conversationRef,
    userTurnRef: input.observation.userTurnRef,
    assistantTurnRef: input.observation.assistantTurnRef,
    selectedModel: input.operation.selectedModel,
    actualReplyModel: null,
    outputKind: 'standard_response',
  });
  assert.equal(result.status, 'recovered');
  input.observation.userMatchCount = 2;
  assert.equal(assess(input).status, 'submission_unknown');
});

test('history requires independently verified identity and one original conversation locator', () => {
  const input = fixture();
  const replacedBinding = { ...input.binding, taskRef: 'fixture:recovery-task', tabRef: 'fixture:recovery-tab' };
  const lookup = {
    ...replacedBinding,
    operationRef: input.operation.operationRef,
    verifiedIdentity: true,
    matches: [{ conversationRef: input.operation.conversationRef }],
  };
  const history = {
    ...input, lookup,
    observation: { ...input.observation, ...replacedBinding },
    readback: { ...input.readback, ...replacedBinding },
  };
  assert.equal(assess(history).status, 'recovered');
  for (const change of [
    { verifiedIdentity: false },
    { workspace: 'Other workspace' },
    { matches: [] },
    { matches: [lookup.matches[0], lookup.matches[0]] },
    { matches: [{ conversationRef: 'fixture:different-chat' }] },
  ]) {
    assert.equal(assess({ ...history, lookup: { ...lookup, ...change } }).status, 'history_unverified');
  }
  delete history.operation.conversationRef;
  assert.equal(assess(history).status, 'history_unverified');
});

test('unresolved submission and incomplete or mismatched readback stop with no replay', () => {
  const input = fixture();
  assert.equal(assess({ ...input, observation: undefined }).status, 'submission_unknown');
  assert.equal(assess({ ...input, observation: {
    ...input.observation, generation: 'streaming',
  } }).status, 'incomplete');
  for (const change of [
    { response: 'Partial text' }, { evidenceRef: input.observation.evidenceRef },
    { assistantReplyTo: 'fixture:different-turn' }, { interrupted: true },
    { terminalControls: false }, { outputKind: 'research_report' },
  ]) {
    assert.equal(assess({ ...input, readback: { ...input.readback, ...change } }).status, 'readback_unverified');
  }
});

test('original journal and exact model requirements stay bound to the original operation', () => {
  const input = fixture();
  assert.equal(assess({ ...input, journal: { ...input.journal, operationRef: 'fixture:other-send' } })
    .status, 'submission_unknown');
  input.operation.requiredActualReplyModel = input.operation.selectedModel;
  assert.equal(assess(input).status, 'incomplete');
  input.observation.actualReplyModel = input.operation.selectedModel;
  input.readback.actualReplyModel = input.operation.selectedModel;
  assert.equal(assess(input).status, 'recovered');
});

test('ordinary discovery routes a natural-language recovery request to the guide', () => {
  const run = spawnSync(process.execPath, [
    'scripts/discover-family.mjs',
    '--catalog', 'templates/chatgpt.synthetic.json',
    '--extension', 'templates/chatgpt-resume.synthetic.json',
    '--', 'Recover a completed ChatGPT response',
  ], { cwd: skill, encoding: 'utf8' });
  assert.equal(run.status, 0, run.stdout || run.stderr);
  const discovery = JSON.parse(run.stdout);
  assert.equal(discovery.status, 'matched');
  assert.equal(discovery.capability.id, 'chatgpt.resume');
  assert.equal(discovery.guides[0].ref, 'references/chatgpt-recovery.md');
  assert.equal(discovery.readiness.every(({ state }) => state === 'documented'), true);
});
