import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as pause } from 'node:timers/promises';
import { createNoLaunchSmokeContext, createMcpStdioClient, runCli } from '../../scripts/smoke-utils.js';

const nativeBinary = process.env.M1_BINARY;
const nativeDigest = process.env.M1_DIGEST;
const chrome = process.env.AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE;
assert.ok(nativeBinary && nativeDigest && chrome);
process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD = nativeBinary;
const context = createNoLaunchSmokeContext({ prefix: 'm1-', sessionPrefix: 'continue' });
const { tempHome, agentHome, socketDir } = context;
context.env = {
  PATH: process.env.PATH, HOME: tempHome, AGENT_BROWSER_HOME: agentHome,
  AGENT_BROWSER_SOCKET_DIR: socketDir, AGENT_BROWSER_RUNTIME_HOST: '1',
  AGENT_BROWSER_RUNTIME_ENVIRONMENT: 'development',
  // Isolate browser state without looking for the clock client in the empty fixture home.
  AGENT_BROWSER_STABLE_TIME_CLIENT: process.env.AGENT_BROWSER_STABLE_TIME_CLIENT
    || join(process.env.HOME, '.local/share/stable-time/client.json'),
  AGENT_BROWSER_STABLE_TIME_BINARY: process.env.AGENT_BROWSER_STABLE_TIME_BINARY || 'stable-time',
  AGENT_BROWSER_FIXTURE_RUN_ID: context.env.AGENT_BROWSER_FIXTURE_RUN_ID,
  AGENT_BROWSER_EXECUTABLE_PATH: chrome, AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: nativeBinary,
  AGENT_BROWSER_ARGS: '--no-sandbox,--disable-background-networking',
  AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY: 'disabled',
  AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS: '0',
  XDG_RUNTIME_DIR: join(tempHome, 'runtime'), XDG_CONFIG_HOME: join(tempHome, 'config'),
  XDG_DATA_HOME: join(tempHome, 'data'),
};
mkdirSync(context.env.XDG_RUNTIME_DIR, { mode: 0o700 });
const entry = fileURLToPath(new URL('./development.ts', import.meta.url));
const mcpArgs = ['mcp', 'serve'];
const routes = {
  application: { command: process.execPath, args: [entry, nativeBinary, nativeDigest, ...mcpArgs] },
  native: { command: nativeBinary, args: mcpArgs },
};
let client, nativeClient, interruptedClient;
const taskIds = [];
const connectionFailures = [];
const targetKeys = ['taskId', 'browserId', 'tabId', 'targetId'];

async function connect(route) {
  const { command, args } = routes[route];
  const connection = createMcpStdioClient({
    context: { ...context, env: { ...context.env, AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: command } },
    args,
    onFatal: (message, stderr) => connectionFailures.push({ route, message, stderr }),
  });
  try {
    await connection.send('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'm1', version: '1' } });
    connection.notify('notifications/initialized');
    const { tools } = await connection.send('tools/list');
    assert.ok(tools.some(tool => tool.name === 'browser_continue'));
  } catch (cause) {
    connection.close();
    throw new Error(`Could not open ${route} MCP connection. ${connection.stderr()}`, { cause });
  }

  let session;
  return {
    ...connection,
    async call(name, args, verifySession = true) {
      const result = await connection.send('tools/call', { name, arguments: args }).catch(cause => {
        throw new Error(`${route} MCP ${name} ${args.action ?? ''} failed. ${connection.stderr()}`, { cause });
      });
      const reply = JSON.parse(result.content[0].text);
      assert.equal(reply.success, true, JSON.stringify(reply));
      assert.ok(reply.session);
      if (verifySession) {
        session ??= reply.session;
        assert.equal(reply.session, session);
      }
      return reply.data;
    },
  };
}

// Bind termination to a pidfd and prove ownership using the disposable profile
// for Chrome or the fixture nonce for its runtime host.
function stopFixtureProcess(pid, executable) {
  assert.ok(Number.isSafeInteger(pid) && pid > 1);
  execFileSync('/usr/bin/python3', ['-I', '-c', String.raw`
import os, select, signal, sys
from pathlib import Path

pid, executable, home, nonce = sys.argv[1:]
with os.fdopen(os.pidfd_open(int(pid)), 'rb') as process:
    proc = Path('/proc') / pid
    assert proc.joinpath('exe').resolve(strict=True) == Path(executable).resolve(strict=True)
    if nonce:
        env = proc.joinpath('environ').read_bytes().split(b'\0')
        assert os.fsencode('HOME=' + home) in env
        assert os.fsencode('AGENT_BROWSER_FIXTURE_RUN_ID=' + nonce) in env
    else:
        args = [os.fsdecode(arg) for arg in proc.joinpath('cmdline').read_bytes().split(b'\0')]
        assert not any(arg.startswith('--type=') for arg in args)
        assert any(
            arg.startswith('--user-data-dir=') and
            Path(arg.split('=', 1)[1]).resolve(strict=True).is_relative_to(Path(home).resolve(strict=True))
            for arg in args
        ), 'Chrome root does not own a fixture profile'
    signal.pidfd_send_signal(process.fileno(), signal.SIGTERM)
    stopped = select.poll()
    stopped.register(process.fileno(), select.POLLIN)
    assert stopped.poll(5000), 'Fixture process did not exit'
`, String(pid), executable, tempHome,
    executable === nativeBinary ? context.env.AGENT_BROWSER_FIXTURE_RUN_ID : ''], { timeout: 10000 });
}

async function openTask(connection, profile) {
  await runCli(context, ['--json', 'runtime', 'create', profile, '--browser-family', 'chrome']);
  const { taskId } = await connection.call('browser_open', {
    profile, profileMode: 'existing', mode: 'automation', taskKey: 'm1',
    serviceName: 'agent-browser-acceptance', agentName: 'm1', taskName: 'Continue synthetic task',
    url: 'data:text/html,<title>Continue</title><h1>Effect count: 0</h1>',
  });
  assert.ok(taskId);
  taskIds.push(taskId);
  return taskId;
}

try {
  client = await connect('application');
  const taskId = await openTask(client, 'm1-local');
  await client.call('browser_command', { taskId, action: 'task_briefing', params: {} });
  const observed = await client.call('browser_continue', { taskId });
  assert.equal(observed.status, 'observed');
  assert.equal(observed.urlObserved, true);
  const readReconnectStatus = () => client.call('browser_reconnect', { taskId, operation: 'status' });
  const liveStatus = await readReconnectStatus();
  assert.equal(liveStatus.status, 'task_retained');
  interruptedClient = client;
  nativeClient = await connect('native');
  const peerTaskId = await openTask(nativeClient, 'm1-native');
  const peerObserved = await nativeClient.call('browser_continue', { taskId: peerTaskId });
  assert.equal(observed.taskId, taskId);
  assert.equal(peerObserved.taskId, peerTaskId);
  for (const key of targetKeys) {
    assert.ok(observed[key]);
    assert.ok(peerObserved[key]);
    assert.notEqual(peerObserved[key], observed[key]);
  }
  for (const key of ['status', 'urlObserved', 'url', 'mode', 'transientPageState']) {
    assert.equal(peerObserved[key], observed[key]);
  }
  client = await connect('application');

  const requestId = 'm1-interrupted-evaluate';
  const readOriginal = async (connection = client) => (await connection.call('browser_command', {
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
        '}, 8000))',
      ].join(' ') },
    },
  }).then(() => { replyArrived = true; }, error => error);
  // Give the owner time to accept the request, then read the record on the
  // other connection while the effect is still pending.
  await pause(1000);
  const pendingOriginal = await readOriginal();
  assert.equal(pendingOriginal.state, 'pending');
  assert.equal(pendingOriginal.requestId, requestId);
  for (const key of targetKeys) {
    assert.equal(pendingOriginal[key], observed[key]);
  }
  assert.equal(replyArrived, false);
  interruptedClient.rejectPending('Fixture client interrupted');
  interruptedClient.close();
  interruptedClient = undefined;
  assert.equal((await pendingReply)?.message, 'Fixture client interrupted');

  // Continue can wait for the active owner command. Read independently while
  // Continue is outstanding so the operation is observed before it settles.
  const [continuedWhilePending, duringContinue] = await Promise.all([
    client.call('browser_continue', { taskId }),
    readOriginal(nativeClient),
  ]);
  assert.deepEqual(duringContinue, pendingOriginal);
  assert.equal(continuedWhilePending.status, 'observed');
  assert.equal(continuedWhilePending.urlObserved, true);
  for (const key of targetKeys) {
    assert.equal(continuedWhilePending[key], pendingOriginal[key]);
  }
  assert.equal(pendingOriginal.retryAllowed, false);

  let original = pendingOriginal;
  for (let attempt = 0; attempt < 100 && original.state === 'pending'; attempt++) {
    await pause(100);
    original = await readOriginal();
  }
  assert.equal(original.state, 'owner_acknowledged');
  assert.equal(original.requestId, requestId);
  assert.equal(original.targetId, pendingOriginal.targetId);
  assert.equal(original.retryAllowed, false);
  // A snapshot reports the resolved browser session; these status tools use
  // the default envelope session and preserve identity in their data.
  const snapshot = await client.call('browser_snapshot', { taskId }, false);
  assert.match(JSON.stringify(snapshot), /Effect count: 1\b/);

  const mode = await client.call('browser_command', { taskId, action: 'mode' });
  assert.equal(mode.taskId, taskId);
  assert.equal(mode.browserId, observed.browserId);
  assert.equal(mode.mode, 'cdp');
  assert.equal(mode.pid, original.processPid);
  stopFixtureProcess(mode.pid, chrome);

  client.close();
  client = await connect('application');
  const retainedStatus = await readReconnectStatus();
  assert.equal(retainedStatus.status, 'task_retained');
  for (const key of ['taskId', 'browserId', 'profileId']) {
    assert.ok(liveStatus[key]);
    assert.equal(retainedStatus[key], liveStatus[key]);
  }
  assert.equal(retainedStatus.recovery.replayAllowed, false);
  const updated = await client.call('browser_continue', { taskId });

  // The independent native task is still live after the application task's
  // Chrome exits. Subject it to the same fixture loss for route parity.
  const peerStillLive = await nativeClient.call('browser_continue', { taskId: peerTaskId });
  assert.equal(peerStillLive.status, 'observed');
  assert.equal(peerStillLive.urlObserved, true);
  for (const key of targetKeys) {
    assert.equal(peerStillLive[key], peerObserved[key]);
  }
  const peerMode = await nativeClient.call('browser_command', { taskId: peerTaskId, action: 'mode' });
  assert.equal(peerMode.taskId, peerTaskId);
  assert.equal(peerMode.browserId, peerObserved.browserId);
  assert.equal(peerMode.mode, 'cdp');
  assert.notEqual(peerMode.pid, mode.pid);
  stopFixtureProcess(peerMode.pid, chrome);
  const peerLoss = await nativeClient.call('browser_continue', { taskId: peerTaskId });
  for (const key of ['status', 'reason', 'nextAction', 'transientPageState']) {
    assert.equal(peerLoss[key], updated[key]);
  }
  assert.equal(peerLoss.modeEvidence.reason, updated.modeEvidence.reason);
  assert.deepEqual(peerLoss.recovery.arguments, { taskId: peerTaskId, operation: 'status' });

  client.close();
  client = await connect('native');
  const rollback = await client.call('browser_continue', { taskId });
  assert.equal(updated.status, 'intervention_required');
  assert.equal(updated.reason, 'original_process_unverified_or_lost');
  assert.equal(updated.modeEvidence.reason, 'process_unavailable');
  assert.deepEqual(updated.recovery.arguments, { taskId, operation: 'status' });
  assert.equal(updated.recovery.tool, 'browser_reconnect');
  assert.match(updated.recovery.resumeCondition, /Check browser_reconnect.*operation status/);
  assert.match(updated.recovery.resumeCondition, /Status reads retained task metadata/);
  assert.match(updated.recovery.resumeCondition, /only after fresh evidence verifies the original browser process and target/);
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
  nativeClient?.close();
  interruptedClient?.rejectPending('Fixture client interrupted');
  interruptedClient?.close();
  client?.close();
  try {
    if (taskIds.length) {
      client = await connect('native');
      for (const taskId of taskIds) {
        await client.call('browser_close', { taskId });
      }
    }
  } finally {
    client?.close();
    // Let the host release its persistent clock helper before the nonce census.
    const hostPid = join(socketDir, 'runtime-host.pid');
    if (existsSync(hostPid)) {
      stopFixtureProcess(Number(readFileSync(hostPid, 'utf8').trim()), nativeBinary);
    }
    await pause(500);
    context.cleanupTempHome();
  }
}
assert.deepEqual(connectionFailures, []);
console.log('Continue preserved the pending request and one page effect. Status remained retained after Chrome exit. Independent native task and same-task rollback matched.');
