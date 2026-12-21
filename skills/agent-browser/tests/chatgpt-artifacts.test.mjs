import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const skill = new URL('../', import.meta.url);
const context = {
  identityId: 'chatgpt.sample-team',
  profileRef: 'fixture:profiles/chatgpt-sample-team',
  workspaceRef: 'fixture:identities/chatgpt.sample-team',
  taskRef: 'fixture:tasks/critique',
  tabRef: 'fixture:tabs/critique',
};
const sample = new URL('templates/chatgpt-artifact-sample.txt', skill);
const original = {
  ...context,
  inputName: 'chatgpt-artifact-sample.txt',
  inputDigest: createHash('sha256').update(readFileSync(sample)).digest('hex'),
  promptRef: 'fixture:prompts/critique-garden-17',
  outputName: 'garden-17-critique.txt',
  requiredPhrases: ['Garden 17', 'Specify the watering schedule.', 'Add a volunteer owner.'],
  destinationRef: 'fixture:private/garden-17-critique.txt',
};
const output = 'Garden 17\nSpecify the watering schedule.\nAdd a volunteer owner.\n';

function run(script, args = [], input) {
  return spawnSync(process.execPath, [script, ...args], {
    cwd: skill, input, encoding: 'utf8',
  });
}

function discover() {
  const result = run('scripts/discover-family.mjs', [
    '--catalog', 'templates/chatgpt.synthetic.json',
    '--extension', 'templates/chatgpt-artifacts.synthetic.json',
    '--', 'Critique a document in ChatGPT',
  ]);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return JSON.parse(result.stdout);
}

function fixture(discovery = discover()) {
  return {
    discovery,
    original: structuredClone(original),
    workspace: { ...context, evidenceRef: 'workspace', source: 'workspace_switcher' },
    upload: { ...context, requestRef: 'upload-1', acknowledgment: 'lost' },
    attachment: {
      ...context, evidenceRef: 'attachment', source: 'composer',
      requestRef: 'upload-1', inputName: original.inputName,
      inputDigest: original.inputDigest, attachmentRef: 'attachment-1', count: 1, state: 'ready',
    },
    send: { ...context, requestRef: 'send-1', acknowledgment: 'lost' },
    reply: {
      ...context, evidenceRef: 'reply', source: 'conversation', requestRef: 'send-1',
      conversationRef: 'conversation-1', userTurnRef: 'turn-1', replyTo: 'turn-1',
      matchingUserTurns: 1, promptRef: original.promptRef, attachmentRef: 'attachment-1',
      outputName: original.outputName, artifactRef: 'artifact-1', state: 'complete',
    },
    download: {
      ...context, requestRef: 'download-1', conversationRef: 'conversation-1',
      artifactRef: 'artifact-1', destinationRef: original.destinationRef, acknowledgment: 'lost',
    },
    downloads: [{
      ...context, evidenceRef: 'downloads', source: 'download_history', requestRef: 'download-1',
      conversationRef: 'conversation-1', artifactRef: 'artifact-1', outputName: original.outputName,
      destinationRef: original.destinationRef, state: 'complete', byteLength: Buffer.byteLength(output),
    }],
    file: {
      evidenceRef: 'file', source: 'local_read', destinationRef: original.destinationRef, text: output,
    },
  };
}

function assess(input, code = 0) {
  const result = run('scripts/chatgpt-artifacts.mjs', [], JSON.stringify(input));
  assert.equal(result.status, code, result.stderr || result.stdout);
  assert.equal(result.stderr, '');
  return JSON.parse(result.stdout);
}

test('discovery routes to the guide and read-only observations recover lost acknowledgments', () => {
  const match = discover();
  assert.equal(match.capability.id, 'chatgpt.document-critique');
  assert.equal(match.readiness.length, 2);
  assert.equal(match.readiness.every(({ state }) => state === 'documented'), true);
  assert.match(readFileSync(new URL(match.guides[0].ref, skill), 'utf8'), /^# .*ChatGPT/m);
  assert.deepEqual(assess(fixture(match)), {
    evidenceScope: 'synthetic',
    status: 'complete',
    nextAction: 'collect_verified_local_artifact',
    retryAllowed: false,
  });
});

test('workspace and attachment reads must establish exact task and a unique ready file', () => {
  const input = fixture();
  for (const change of [
    { workspace: { ...input.workspace, workspaceRef: 'fixture:identities/foreign' } },
    { workspace: { ...input.workspace, source: 'tool_acknowledgment' } },
  ]) {
    assert.equal(assess({ ...input, ...change }).status, 'workspace_unverified');
  }
  for (const attachment of [
    undefined,
    { ...input.attachment, count: 2 },
    { ...input.attachment, state: 'pending' },
    { ...input.attachment, inputDigest: 'wrong sample digest' },
    { ...input.attachment, requestRef: 'another-upload' },
    { ...input.attachment, tabRef: 'peer tab' },
    { ...input.attachment, source: 'tool_acknowledgment' },
  ]) {
    assert.deepEqual(assess({ ...input, attachment }), {
      evidenceScope: 'synthetic',
      status: 'upload_unresolved',
      nextAction: 'inspect_original_attachment',
      retryAllowed: false,
    });
  }
});

test('only the complete critique reply to the original attached prompt can supply an artifact', () => {
  const input = fixture();
  for (const change of [
    { attachmentRef: 'another-file' },
    { requestRef: 'duplicate-send' },
    { matchingUserTurns: 2 },
    { replyTo: 'another-turn' },
    { promptRef: 'another-prompt' },
    { state: 'generating' },
  ]) {
    assert.equal(assess({ ...input, reply: { ...input.reply, ...change } }).status, 'critique_unresolved');
  }
});

test('uncertain download recognizes one exact completed transfer and never issues another', () => {
  const input = fixture();
  const [record] = input.downloads;
  for (const downloads of [
    [],
    [record, { ...record, evidenceRef: 'copy' }],
    [{ ...record, evidenceRef: input.reply.evidenceRef }],
    [{ ...record, state: 'partial' }],
    [{ ...record, conversationRef: 'another-conversation' }],
    [{ ...record, artifactRef: 'unrelated-file' }],
    [{ ...record, requestRef: 'different-download' }],
    [{ ...record, destinationRef: 'different-destination' }],
  ]) {
    const result = assess({ ...input, downloads });
    assert.equal(result.status, 'download_unresolved');
    assert.equal(result.retryAllowed, false);
  }
  assert.equal(assess({ ...input, downloads: [
    { ...record, requestRef: 'unrelated-download', destinationRef: 'other-file' }, record,
  ] }).status, 'complete');
});

test('local file must be independently read, complete, and satisfy the expected critique', () => {
  const input = fixture();
  for (const file of [
    undefined,
    { ...input.file, evidenceRef: input.downloads[0].evidenceRef },
    { ...input.file, destinationRef: 'other-file' },
    { ...input.file, text: 'Garden 17\n' },
    { ...input.file, text: output.replace('watering', 'harvestx') },
  ]) {
    const result = assess({ ...input, file });
    assert.equal(result.status, 'artifact_unverified');
    assert.equal(result.retryAllowed, false);
    assert.doesNotMatch(JSON.stringify(result), /Garden|private|critique\.txt/i);
  }
});

test('local or malformed evidence cannot become a fixture result or leak input', () => {
  const input = fixture();
  assert.equal(assess({ ...input, discovery: { ...input.discovery, evidenceScope: 'local' } }, 2).status,
    'invalid_fixture');
  assert.equal(assess({ ...input, original: { ...input.original, requiredPhrases: [] } }, 2).status,
    'invalid_fixture');
  const failure = run('scripts/chatgpt-artifacts.mjs', [], '{private-content}');
  assert.equal(failure.status, 2);
  assert.doesNotMatch(failure.stdout + failure.stderr, /private-content/);
});
