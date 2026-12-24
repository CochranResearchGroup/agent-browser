#!/usr/bin/env node
/** Exact terminal shutdown acceptance in one disposable local namespace. */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { mkdirSync, readFileSync, readdirSync, readlinkSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createMcpStdioClient, createSmokeContext } from './smoke-utils.js';

const binary = process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD;
const chrome = process.env.AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE;
const browserless = process.argv[2] === '--browserless';
assert(process.argv.length === (browserless ? 3 : 2), 'Only --browserless is supported');
assert(process.platform === 'linux' && binary?.startsWith('/') && (browserless || chrome?.startsWith('/')),
  'Pin absolute local Linux candidate and browser executables');
const context = createSmokeContext({ prefix: 'ab-terminal-', sessionPrefix: 'terminal' });
const executable = realpathSync(binary);
const candidateSha256 = createHash('sha256').update(readFileSync(executable)).digest('hex');
const fixtureNonce = randomUUID();
context.env = {
  HOME: context.tempHome,
  TMPDIR: context.tempHome,
  PATH: '/usr/bin:/bin',
  AGENT_BROWSER_HOME: context.agentHome,
  AGENT_BROWSER_SOCKET_DIR: context.socketDir,
  AGENT_BROWSER_RUNTIME_HOST: '1',
  AGENT_BROWSER_WORKSTATION_ROOT: context.tempHome,
  AGENT_BROWSER_EXECUTABLE_PATH: chrome,
  AGENT_BROWSER_FIXTURE_RUN_ID: fixtureNonce,
  AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: executable,
  XDG_RUNTIME_DIR: join(context.tempHome, 'runtime'),
  XDG_CONFIG_HOME: join(context.tempHome, 'config'),
  XDG_DATA_HOME: join(context.tempHome, 'data'),
};
mkdirSync(context.env.XDG_RUNTIME_DIR, { mode: 0o700 });
const captured = new Map();
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function procIdentity(pid) {
  try {
    const base = `/proc/${pid}`;
    const stat = readFileSync(join(base, 'stat'), 'utf8');
    const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    if (fields[0] === 'Z') return null;
    return {
      pid,
      start: fields[19],
      executable: readlinkSync(join(base, 'exe')),
      argv: readFileSync(join(base, 'cmdline'), 'utf8').split('\0'),
    };
  } catch { return null; }
}
function sameProcess(saved) {
  const current = procIdentity(saved.pid);
  return current?.start === saved.start && current?.executable === saved.executable;
}
// An exiting process may lose /proc/PID/exe while still flushing its profile.
function stillRunning({ pid, start }) {
  try {
    const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
    const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    return fields[19] === start && !['Z', 'X', 'x'].includes(fields[0]);
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ESRCH') return false;
    throw error;
  }
}
function ownedProcesses() {
  return readdirSync('/proc').filter((name) => /^\d+$/.test(name)).map(Number)
    .map(procIdentity).filter((record) => {
      if (!record) return false;
      try {
        const environment = readFileSync(`/proc/${record.pid}/environ`, 'utf8').split('\0');
        return environment.includes(`HOME=${context.tempHome}`)
          && environment.includes(`AGENT_BROWSER_HOME=${context.agentHome}`)
          && environment.includes(`AGENT_BROWSER_FIXTURE_RUN_ID=${fixtureNonce}`)
          && sameProcess(record);
      } catch { return false; }
    });
}
async function waitFor(predicate, label, timeout = 8000) {
  const end = performance.now() + timeout;
  while (performance.now() < end) {
    if (await predicate()) return;
    await delay(25);
  }
  assert.fail(label);
}
function cli(...args) {
  return JSON.parse(execFileSync(executable, ['install', 'workstation', 'shutdown', ...args, '--json'], {
    env: context.env, encoding: 'utf8', timeout: 35000,
  }));
}
async function request(client, method, params) {
  let timer;
  try {
    return await Promise.race([
      client.send(method, params),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`MCP ${method} timed out`)), 120000);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}
async function browserVersion(port) {
  const response = await fetch(`http://127.0.0.1:${port}/json/version`, { signal: AbortSignal.timeout(1500) });
  assert(response.ok, 'Observe the original local CDP endpoint');
  return (await response.json()).webSocketDebuggerUrl;
}
function seedFailedUpgrade() {
  const adoption = join(context.agentHome, 'runtime-adoption');
  const transactionDir = join(adoption, 'transactions');
  mkdirSync(transactionDir, { recursive: true, mode: 0o700 });
  const drain = join(adoption, 'admission-drain.json');
  writeFileSync(drain, 'stale malformed drain', { mode: 0o600 });
  const corpus = JSON.parse(readFileSync(new URL('../docs/dev/fixtures/runtime-adoption/schema-samples.v1.json', import.meta.url)));
  const failed = { ...corpus.upgradeTransaction, state: 'failed_preserved_old_generation' };
  const transaction = join(transactionDir, 'failed-fixture.json');
  const failedBytes = JSON.stringify(failed);
  writeFileSync(transaction, failedBytes, { mode: 0o600 });
  const staleDirectory = join(context.socketDir, 'runtime-hosts', 'stale');
  mkdirSync(staleDirectory, { recursive: true, mode: 0o700 });
  const unrelated = procIdentity(process.pid);
  assert(unrelated);
  writeFileSync(join(staleDirectory, 'runtime-host.identity.json'), JSON.stringify({
    pid: unrelated.pid, executablePath: unrelated.executable, startToken: 'linux:stale:0',
  }), { mode: 0o600 });
  return { drain, transaction, failedBytes, unrelated };
}
function verifyHistory(applied, { drain, transaction, failedBytes, unrelated }) {
  const { postconditions } = applied.result;
  assert.equal(postconditions.drain[0].state, 'malformed_retained');
  assert(postconditions.transactions.some((record) =>
    record.name === 'upgrade_transaction:failed-fixture.json'
      && record.transactionState === 'failed_preserved_old_generation'));
  assert(postconditions.transactions.some((record) =>
    record.state === 'stale_recorded_process_absent' && record.name.endsWith('/stale')));
  assert(sameProcess(unrelated), 'Stale PID evidence never authorizes a signal to its current occupant');
  assert.equal(readFileSync(drain, 'utf8'), 'stale malformed drain');
  assert.equal(readFileSync(transaction, 'utf8'), failedBytes);
}
function verifyReplay(applied, planPath, plan) {
  const original = readFileSync(applied.receipt);
  const replay = cli('apply', '--plan', planPath, '--expected-digest', plan.digest);
  assert.equal(replay.replayed, true);
  assert.deepEqual(readFileSync(applied.receipt), original);
}

function runBrowserless() {
  const history = seedFailedUpgrade();
  const plan = cli('plan');
  assert.equal(plan.targets.root, context.tempHome);
  for (const key of ['browsers', 'units', 'machinery', 'blockers']) {
    assert.deepEqual(plan.targets[key], [], key);
  }
  const planPath = join(context.tempHome, 'terminal-plan.json');
  writeFileSync(planPath, JSON.stringify(plan), { mode: 0o600 });
  const args = ['apply', '--plan', planPath, '--expected-digest'];
  assert.throws(() => cli(...args, '0'.repeat(64)), (error) =>
    error.status === 1 && JSON.parse(error.stdout).error === 'terminal_shutdown_plan_identity_mismatch');
  const applied = cli(...args, plan.digest);
  assert.equal(applied.result.phase, 'completed');
  assert.equal(applied.replayed, false);
  verifyHistory(applied, history);
  verifyReplay(applied, planPath, plan);
  console.log(JSON.stringify({ success: true, browserless: true, candidateSha256 }));
}

async function runBrowser() {
  const client = createMcpStdioClient({ context, args: ['mcp', 'serve'], onFatal: () => {} });
  await request(client, 'initialize', { protocolVersion: '2025-06-18', capabilities: {},
    clientInfo: { name: 'terminal-shutdown-fixture', version: '1' } });
  client.notify('notifications/initialized');
  const opened = await request(client, 'tools/call', { name: 'browser_open', arguments: {
    serviceName: 'terminal-shutdown-fixture', agentName: 'terminal-shutdown-fixture',
    taskName: 'Preserve local browser during terminal shutdown', taskKey: 'terminal',
    profile: 'terminal-preserve', profileMode: 'persistent',
    url: 'data:text/html,<title>Terminal shutdown fixture</title>',
  } });
  const result = JSON.parse(opened.content.find((entry) => entry.type === 'text').text);
  assert.equal(result.success, true, JSON.stringify(result));
  const profile = join(context.agentHome, 'runtime-profiles', 'terminal-preserve', 'user-data');
  const browser = ownedProcesses().find((record) => record.argv.includes(`--user-data-dir=${profile}`)
    && !record.argv.some((arg) => arg.startsWith('--type=')));
  assert(browser, 'Pin the exact original browser instance');
  const hostPid = Number(readFileSync(join(context.socketDir, 'runtime-host.pid'), 'utf8'));
  const host = ownedProcesses().find((record) => record.pid === hostPid && record.executable === executable);
  assert(host, 'Pin the exact local Agent Browser runtime host');
  for (const process_ of ownedProcesses()) captured.set(process_.pid, process_);

  const lock = readlinkSync(join(profile, 'SingletonLock'));
  assert(lock.endsWith(`-${browser.pid}`));
  const port = Number(readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]);
  const endpoint = await browserVersion(port);

  const history = seedFailedUpgrade();
  const draft = cli('plan');
  assert.equal(draft.targets.browsers.length, 1);
  assert.equal(draft.targets.browsers[0].disposition, 'reject_as_ambiguous');
  const plan = cli('plan', '--preserve', draft.targets.browsers[0].id);
  assert.equal(plan.targets.root, context.tempHome);
  assert.deepEqual(plan.targets.units, []);
  assert.deepEqual(plan.targets.blockers, []);
  assert.equal(plan.targets.browsers.length, 1);
  assert.equal(plan.targets.browsers[0].disposition, 'preserve', plan.targets.browsers[0].blocker ?? undefined);
  for (const target of plan.targets.machinery) {
    const owned = captured.get(target.process.pid);
    assert(owned && owned.executable === executable && sameProcess(owned),
      'Only the exact fixture candidate processes may be retired');
  }
  assert.equal(plan.targets.browsers[0].process.pid, browser.pid);
  assert.equal(plan.targets.browsers[0].blocker, null);
  assert(plan.targets.machinery.some((target) => target.process.pid === host.pid));
  const planPath = join(context.tempHome, 'terminal-plan.json');
  writeFileSync(planPath, JSON.stringify(plan), { mode: 0o600 });
  const applied = cli('apply', '--plan', planPath, '--expected-digest', plan.digest);
  assert.equal(applied.result.phase, 'completed');
  assert.equal(applied.result.postconditions.authority.browserRuntimeSessions, 'released');
  assert.equal(applied.result.postconditions.machinery.exactProcessesAbsent, true);
  assert.equal(applied.result.postconditions.listeners.runtimeSocketListenersAbsent, true);
  assert.equal(applied.result.postconditions.browsers[0].profile, 'externally_occupied');
  verifyHistory(applied, history);
  const { DatabaseSync } = process.getBuiltinModule('node:sqlite');
  const database = new DatabaseSync(join(context.agentHome, 'service', 'runtime.sqlite3'), { readOnly: true });
  try {
    const read = database.prepare('SELECT json FROM state_documents WHERE kind = ?');
    const state = JSON.parse(read.get('browser_session_state').json);
    assert.deepEqual(state.browsers, {});
    assert.deepEqual(state.sessions, {});
    const custody = JSON.parse(read.get(`terminal_shutdown_authority:${plan.digest}`).json);
    assert.equal(custody[plan.targets.browsers[0].id].pid, browser.pid);
  } finally {
    database.close();
  }

  assert(sameProcess(browser), 'Same physical Chromium survives');
  assert(!sameProcess(host), 'Original owner exits');
  assert.equal(await browserVersion(port), endpoint);
  assert.equal(readlinkSync(join(profile, 'SingletonLock')), lock);
  verifyReplay(applied, planPath, plan);
  assert(sameProcess(browser), 'Reapplying the reviewed plan leaves the original browser live');
  assert.equal(createHash('sha256').update(readFileSync(executable)).digest('hex'), candidateSha256);
  console.log(JSON.stringify({
    success: true, candidateSha256,
    runtimeHost: host.pid, browser: browser.pid, planDigest: plan.digest,
    custodyReleased: true, profileOccupied: true, replayVerified: true,
  }));
}

try {
  if (browserless) runBrowserless();
  else await runBrowser();
} catch (error) {
  console.error('Fixture failed before cleanup', error);
  throw error;
} finally {
  for (const record of ownedProcesses()) captured.set(record.pid, record);
  const cleanup = fileURLToPath(new URL('./viewer-fixture-signals.py', import.meta.url));
  const identities = [...captured.values()].map(({ pid, start }) => `${pid}:${start}`);
  if (identities.length && !browserless) {
    execFileSync('/usr/bin/python3', ['-I', cleanup, 'TERM', ...identities], { timeout: 10000 });
  }
  await waitFor(() => ownedProcesses().length === 0 && ![...captured.values()].some(stillRunning),
    'Zero exact fixture-owned process residue', 45000);
  console.log('Fixture census: zero owned process residue');
  context.cleanupTempHome();
}
