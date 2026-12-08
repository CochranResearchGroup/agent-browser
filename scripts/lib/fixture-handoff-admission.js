import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { randomUUID } from 'node:crypto';
import { installReplyLossProxy } from './fixture-reply-loss.js';

export async function exerciseHandoffAdmission({ task, call, context, probe }) {
  const address = { taskId: task.taskId };
  const conflicts = [];
  const control = () => call('browser_control', { ...address, operation: 'status' });
  const initialControl = (await control()).control;
  assert.equal(initialControl.owner, 'agent');
  const before = await call('browser_continue', address);
  assert.equal(typeof before.targetId, 'string');
  const requestId = randomUUID();
  const proxy = await installReplyLossProxy(context.socketDir);
  try {
    proxy.arm('click');
    await assert.rejects(call('browser_click', { ...address, requestId, selector: 'body' }));
    assert.equal(proxy.drops, 1);
    assert.equal(proxy.lastDroppedSuccess, true);
  } finally {
    await proxy.restore();
  }
  const readOriginal = () => call('browser_command', {
    ...address, action: 'task_operation', params: { requestId },
  });
  const original = (await readOriginal()).operation;
  assert.equal(original.state, 'uncertain');
  assert.equal(original.retryAllowed, false);
  assert.deepEqual(probe.events.map(event => event.type), ['click']);
  console.log('Admission fixture confirmed one original click with a lost reply');

  const db = context.agentHome + '/service/runtime.sqlite3';
  const store = operation => execFileSync('/usr/bin/python3', [
    fileURLToPath(new URL('./fixture-admission-store.py', import.meta.url)),
    operation, db, task.browserId,
  ], {encoding: 'utf8'}).trim();
  async function inspectRefusal(cause) {
    const failure = await call('browser_handoff', address).then(() => null, err => err.message);
    assert(failure, `Handoff should refuse an actual ${cause} conflict`);
    const payload = JSON.parse(failure.slice(failure.indexOf('{'))).data;
    assert(payload.message.startsWith(`browser_session_activity_admission_conflict:${cause}:`),
      `Unexpected handoff refusal: ${payload.message}`);
    const next = payload.failure.executableNextAction;
    assert.equal(next.executable, true);
    assert.equal(next.tool, 'browser_reconnect');
    assert.deepEqual(next.arguments, { ...address, operation: 'status' });
    console.log('Admission fixture received', cause, 'and is inspecting its recovery action');
    const status = await call(next.tool, next.arguments);
    assert.equal(status.taskId, task.taskId);
    assert.deepEqual((await readOriginal()).operation, original);
    const currentControl = (await control()).control;
    assert.equal(currentControl.epoch, initialControl.epoch);
    assert.equal(currentControl.owner, initialControl.owner);
    console.log('Admission fixture verified exact-task recovery status for', cause);
    conflicts.push({
      cause: payload.message.split(':')[1],
      nextTool: next.tool,
      nextOperation: next.arguments.operation,
      status: status.status,
    });
  }
  store('deny_activity_write');
  try {
    await inspectRefusal('evidence_unavailable');
  } finally {
    store('restore_activity_write');
  }
  const generations = JSON.parse(store('change_generation'));
  if (generations.coverage === 'held_generation_observation') {
    try {
      await inspectRefusal('current_desktop_changed');
    } finally {
      store('restore_generation');
    }
  } else {
    assert.equal(generations.coverage, 'installed_schema_predates_selection_projection');
  }
  console.log('Admission fixture reconnecting the original retained task');
  const reconnect = await call('browser_reconnect', {...address, operation: 'reconnect'});
  for (const key of ['taskId', 'browserId', 'tabId', 'targetId']) {
    assert.equal(reconnect[key], before[key], key);
  }
  assert.deepEqual((await readOriginal()).operation, original);
  console.log('Admission fixture verified the same target and original operation');
  return {
    ownerBeforeHandoff: initialControl.owner,
    originalRequest: original.requestId,
    originalState: original.state,
    retryAllowed: original.retryAllowed,
    conflicts,
    generations,
    sameTargetAfterReconnect: true,
  };
}
