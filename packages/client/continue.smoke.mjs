import assert from 'node:assert/strict';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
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
let client, task, session;
async function connect(application) {
  context.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD = application ? process.execPath : binary;
  session = undefined;
  client = createMcpStdioClient({
    context, args: [...(application ? [entry, binary, digest] : []), 'mcp', 'serve'],
    onFatal: message => { throw new Error(message); },
  });
  await client.send('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'm1', version: '1' } });
  client.notify('notifications/initialized');
  const { tools } = await client.send('tools/list');
  assert.ok(tools.some(tool => tool.name === 'browser_continue'));
}
async function call(name, args) {
  const result = await client.send('tools/call', { name, arguments: args });
  const reply = JSON.parse(result.content[0].text);
  assert.equal(reply.success, true, JSON.stringify(reply));
  assert.ok(reply.session);
  session ??= reply.session;
  assert.equal(reply.session, session);
  return reply.data;
}
try {
  await runCli(context, ['--json', 'runtime', 'create', 'm1-local', '--browser-family', 'chrome']);
  await connect(true);
  task = await call('browser_open', {
    profile: 'm1-local', profileMode: 'existing', mode: 'automation', taskKey: 'm1',
    serviceName: 'agent-browser-acceptance', agentName: 'm1', taskName: 'Continue synthetic task',
    url: 'data:text/html,<title>Continue</title>',
  });
  const { taskId } = task;
  await call('browser_command', { taskId, action: 'task_briefing', params: {} });
  const observed = await call('browser_continue', { taskId });
  assert.equal(observed.status, 'observed');
  client.close();
  await connect(false);
  const direct = await call('browser_continue', { taskId });
  for (const key of ['taskId', 'browserId', 'tabId', 'targetId']) {
    assert.ok(observed[key]);
    assert.equal(observed[key], direct[key]);
  }
  assert.equal(direct.status, observed.status);
  console.log('Continue and native rollback preserved the original task and target');
} finally {
  try {
    if (task) await call('browser_close', { taskId: task.taskId });
  } finally {
    client?.close();
    await new Promise(resolve => setTimeout(resolve, 500));
    context.cleanupTempHome();
  }
}
