import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as pause } from 'node:timers/promises';
import { createNoLaunchSmokeContext, createMcpStdioClient, runCli } from '../../scripts/smoke-utils.js';

const binary = process.env.M1_BINARY;
const digest = process.env.M1_DIGEST;
const chrome = process.env.AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE;
assert.ok(binary && digest && chrome);
process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD = binary;
const context = createNoLaunchSmokeContext({ prefix: 'm1-', sessionPrefix: 'continue' });
const { tempHome, agentHome, socketDir } = context;
context.env = {
  PATH: process.env.PATH, HOME: tempHome, AGENT_BROWSER_HOME: agentHome,
  AGENT_BROWSER_SOCKET_DIR: socketDir, AGENT_BROWSER_RUNTIME_HOST: '1',
  AGENT_BROWSER_RUNTIME_ENVIRONMENT: 'development',
  AGENT_BROWSER_FIXTURE_RUN_ID: context.env.AGENT_BROWSER_FIXTURE_RUN_ID,
  AGENT_BROWSER_EXECUTABLE_PATH: chrome, AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: binary,
  AGENT_BROWSER_ARGS: '--no-sandbox,--disable-background-networking',
  AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY: 'disabled',
  XDG_RUNTIME_DIR: join(tempHome, 'runtime'), XDG_CONFIG_HOME: join(tempHome, 'config'),
  XDG_DATA_HOME: join(tempHome, 'data'),
};
mkdirSync(context.env.XDG_RUNTIME_DIR, { mode: 0o700 });
const entry = fileURLToPath(new URL('./development.ts', import.meta.url));
let client, interruptedClient, task, session;
const connectionFailures = [];
async function connect(application) {
  const route = application ? 'application' : 'native';
  context.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD = application ? process.execPath : binary;
  session = undefined;
  client = createMcpStdioClient({
    context, args: [...(application ? [entry, binary, digest] : []), 'mcp', 'serve'],
    onFatal: (message, stderr) => connectionFailures.push({ route, message, stderr }),
  });
  try {
    await client.send('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'm1', version: '1' } });
    client.notify('notifications/initialized');
    const { tools } = await client.send('tools/list');
    assert.ok(tools.some(tool => tool.name === 'browser_continue'));
  } catch (cause) {
    throw new Error(`Could not open ${route} MCP connection. ${client.stderr()}`, { cause });
  }
}
async function call(name, args, verifySession = true) {
  const result = await client.send('tools/call', { name, arguments: args }).catch(cause => {
    throw new Error(`MCP ${name} ${args.action ?? ''} failed. ${client.stderr()}`, { cause });
  });
  const reply = JSON.parse(result.content[0].text);
  assert.equal(reply.success, true, JSON.stringify(reply));
  assert.ok(reply.session);
  if (verifySession) {
    session ??= reply.session;
    assert.equal(reply.session, session);
  }
  return reply.data;
}
// The public mode read identifies the Chrome root. Bind the signal to this
// process and require its profile beneath the disposable home.
function stopFixtureChrome(pid) {
  assert.ok(Number.isSafeInteger(pid) && pid > 1);
  execFileSync('/usr/bin/python3', ['-I', '-c', `
import os, select, signal, sys
from pathlib import Path

pid, chrome, home = sys.argv[1:]
with os.fdopen(os.pidfd_open(int(pid)), 'rb') as process:
    proc = Path('/proc') / pid
    assert proc.joinpath('exe').resolve(strict=True) == Path(chrome).resolve(strict=True)
    args = [os.fsdecode(arg) for arg in proc.joinpath('cmdline').read_bytes().split(b'\\0')]
    assert not any(arg.startswith('--type=') for arg in args)
    assert any(
        arg.startswith('--user-data-dir=') and
        Path(arg.split('=', 1)[1]).resolve(strict=True).is_relative_to(Path(home).resolve(strict=True))
        for arg in args
    ), 'Chrome root does not own a fixture profile'
    signal.pidfd_send_signal(process.fileno(), signal.SIGTERM)
    stopped = select.poll()
    stopped.register(process.fileno(), select.POLLIN)
    assert stopped.poll(5000), 'Fixture Chrome did not exit'
`, String(pid), chrome, tempHome], { timeout: 10000 });
}

try {
  await runCli(context, ['--json', 'runtime', 'create', 'm1-local', '--browser-family', 'chrome']);
  await connect(true);
  task = await call('browser_open', {
    profile: 'm1-local', profileMode: 'existing', mode: 'automation', taskKey: 'm1',
    serviceName: 'agent-browser-acceptance', agentName: 'm1', taskName: 'Continue synthetic task',
    url: 'data:text/html,<title>Continue</title><h1>Effect count: 0</h1>',
  });
  const { taskId } = task;
  await call('browser_command', { taskId, action: 'task_briefing', params: {} });
  const observed = await call('browser_continue', { taskId });
  assert.equal(observed.status, 'observed');
  interruptedClient = client;
  await connect(false);
  const direct = await call('browser_continue', { taskId });
  for (const key of ['taskId', 'browserId', 'tabId', 'targetId']) {
    assert.ok(observed[key]);
    assert.equal(observed[key], direct[key]);
  }
  assert.equal(direct.status, observed.status);

  const requestId = 'm1-interrupted-evaluate';
  const readOriginal = async () => (await call('browser_command', {
    taskId, action: 'task_operation', params: { requestId },
  })).operation;
  let replyArrived = false;
  const pendingReply = interruptedClient.send('tools/call', {
    name: 'browser_command',
    arguments: {
      taskId, requestId, action: 'evaluate',
      params: { script: [
        'new Promise(done => setTimeout(() => {',
        'const count = document.querySelector("h1");',
        'count.textContent = "Effect count: " + (Number(count.textContent.split(": ")[1]) + 1);',
        'done(count.textContent);',
        '}, 4000))',
      ].join(' ') },
    },
  }).then(() => { replyArrived = true; }, error => error);
  // Give the owner time to accept the request, then read the record on the
  // other connection while the effect is still pending.
  await pause(1000);
  const abandoned = await readOriginal();
  assert.equal(abandoned.state, 'pending');
  assert.equal(abandoned.requestId, requestId);
  for (const key of ['taskId', 'browserId', 'tabId', 'targetId']) {
    assert.equal(abandoned[key], observed[key]);
  }
  assert.equal(replyArrived, false);
  interruptedClient.rejectPending('Fixture client interrupted');
  interruptedClient.close();
  interruptedClient = undefined;
  assert.equal((await pendingReply)?.message, 'Fixture client interrupted');

  let original = abandoned;
  for (let attempt = 0; attempt < 60 && original.state === 'pending'; attempt++) {
    await pause(100);
    original = await readOriginal();
  }
  assert.equal(original.state, 'owner_acknowledged');
  assert.equal(original.requestId, requestId);
  assert.equal(original.targetId, abandoned.targetId);
  assert.equal(original.retryAllowed, false);
  // A snapshot reports the resolved browser session; these status tools use
  // the default envelope session and preserve identity in their data.
  const snapshot = await call('browser_snapshot', { taskId }, false);
  assert.match(JSON.stringify(snapshot), /Effect count: 1\b/);

  const mode = await call('browser_command', { taskId, action: 'mode' });
  assert.equal(mode.taskId, taskId);
  assert.equal(mode.browserId, observed.browserId);
  assert.equal(mode.mode, 'cdp');
  assert.equal(mode.pid, original.processPid);
  stopFixtureChrome(mode.pid);

  client.close();
  await connect(true);
  const updated = await call('browser_continue', { taskId });
  client.close();
  await connect(false);
  const rollback = await call('browser_continue', { taskId });
  assert.equal(updated.status, 'intervention_required');
  assert.equal(updated.reason, 'original_process_unverified_or_lost');
  assert.equal(updated.modeEvidence.reason, 'process_unavailable');
  assert.deepEqual(updated.recovery.arguments, { taskId, operation: 'status' });
  assert.equal(updated.recovery.tool, 'browser_reconnect');
  assert.match(updated.recovery.resumeCondition, /Check browser_reconnect.*operation status.*original browser process and target/);
  assert.match(updated.recovery.resumeCondition, /Reconnect status cannot establish whether an earlier action completed/);
  assert.match(updated.recovery.resumeCondition, /browser_command with action task_operation, the original taskId and its requestId in params/);
  assert.match(updated.recovery.resumeCondition, /Browser-wide pending counts cannot establish the outcome. Do not replay uncertain operations/);
  assert.deepEqual(await readOriginal(), original);
  assert.notEqual(updated.recovery.resumeCondition, rollback.recovery.resumeCondition);
  updated.recovery.resumeCondition = rollback.recovery.resumeCondition;
  // These independently observed timestamps may differ. All other evidence
  // must agree, including the original task and mode references.
  delete updated.modeEvidence.observedAtMs;
  delete rollback.modeEvidence.observedAtMs;
  assert.deepEqual(updated, rollback);
} finally {
  interruptedClient?.rejectPending('Fixture client interrupted');
  interruptedClient?.close();
  client?.close();
  try {
    if (task) {
      await connect(false);
      await call('browser_close', { taskId: task.taskId });
    }
  } finally {
    client?.close();
    await pause(500);
    context.cleanupTempHome();
  }
}
assert.deepEqual(connectionFailures, []);
console.log('Continue preserved the interrupted operation and directed recovery to its original record');
