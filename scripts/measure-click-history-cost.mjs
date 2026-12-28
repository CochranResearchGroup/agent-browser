#!/usr/bin/env node
/** Click cost as retained session history grows (#1062).
 * Each arm has its own temporary home, runtime host and headless browser, and
 * arms take turns so host load affects them alike. History is synthetic.
 * No installed service, private profile or external site is used.
 *
 * Required: AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD, AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE
 * and AGENT_BROWSER_LATENCY_STABLE_TIME_CLIENT, each an absolute path.
 * Optional: AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY,
 * AGENT_BROWSER_CLICK_COST_SAMPLES (3 to 60, default 6) and
 * AGENT_BROWSER_CLICK_COST_SCALES (history sizes, default 0,0.5,1).
 * After timing, a few actions of each kind run under strace to count stored
 * bytes by file. The report flags any click, fill or evaluate that reads or writes
 * more than 64 KiB. SQLite's checkpoint later copies written pages into the main
 * file. That copy is reported on its own and is also part of the full total.
 */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { createMcpStdioClient, createSmokeContext, parseJsonOutput, runCli } from './smoke-utils.js';
import { addSyntheticHistory, clickInputRecordSizes, sessionRecordSizes, sessionStateBytes } from './lib/synthetic-session-history.mjs';
import { clickCostResult, storedBytesDuring, traceArguments } from './lib/click-store-trace.mjs';

assert.equal(process.platform, 'linux', 'This benchmark reads Linux process accounting');
const binary = process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD;
const browser = process.env.AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE;
const clockConfig = process.env.AGENT_BROWSER_LATENCY_STABLE_TIME_CLIENT;
for (const [name, value] of Object.entries({ binary, browser, clockConfig })) {
  assert(value && isAbsolute(value) && existsSync(value), `Pin an existing absolute ${name} path`);
}
const samples = Number(process.env.AGENT_BROWSER_CLICK_COST_SAMPLES ?? 6);
assert(Number.isSafeInteger(samples) && samples >= 3 && samples <= 60, 'Use 3 to 60 clicks per arm');
const scales = (process.env.AGENT_BROWSER_CLICK_COST_SCALES ?? '0,0.5,1').split(',').map(Number);
assert(scales[0] === 0 && scales.length >= 2 && scales.every((s) => Number.isFinite(s) && s >= 0 && s <= 10), 'Start scales at 0 and add at least one size up to 10');

const tracedClicks = 5;
const longUseClicks = 100;
const storedByteGoal = 64 * 1024;
const page = `data:text/html,${encodeURIComponent('<title>Click cost</title><button id="go" style="width:200px;height:80px" onclick="window.clicks=(window.clicks||0)+1">go</button><input id="text">')}`;
const tickMs = 1000 / Number(execFileSync('getconf', ['CLK_TCK'], { encoding: 'utf8' }));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
let interrupted = false;
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => { interrupted = true; });

async function connect(env, args, protocolVersion) {
  const client = createMcpStdioClient({ context: { env }, args, onFatal: () => {} });
  await client.send('initialize', { protocolVersion, capabilities: {}, clientInfo: { name: 'click-history-cost', version: '1' } });
  client.notify('notifications/initialized');
  return client;
}

const usage = (pid) => {
  const fields = readFileSync(`/proc/${pid}/stat`, 'utf8').split(')').at(-1).trim().split(/\s+/);
  const io = readFileSync(`/proc/${pid}/io`, 'utf8');
  const bytes = (key) => Number(new RegExp(`^${key}: (\\d+)`, 'm').exec(io)[1]);
  return { cpuMs: (Number(fields[11]) + Number(fields[12])) * tickMs, bytesRead: bytes('rchar'), bytesWritten: bytes('write_bytes') };
};

class Arm {
  constructor(scale) {
    this.scale = scale;
    this.clicks = 0;
    this.context = createSmokeContext({ prefix: 'ab-click-cost-', sessionPrefix: 'cost' });
    const { agentHome, socketDir, tempHome } = this.context;
    const env = Object.fromEntries(Object.entries(this.context.env).filter(([key]) => !key.startsWith('AGENT_BROWSER_') && !key.startsWith('XDG_')));
    Object.assign(env, {
      AGENT_BROWSER_HOME: agentHome, AGENT_BROWSER_SOCKET_DIR: socketDir, AGENT_BROWSER_RUNTIME_HOST: '1',
      AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: binary, AGENT_BROWSER_EXECUTABLE_PATH: browser,
      AGENT_BROWSER_ARGS: '--no-sandbox,--disable-background-networking',
      AGENT_BROWSER_IDLE_TIMEOUT_MS: '0', AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS: '0',
      AGENT_BROWSER_STABLE_TIME_CLIENT: clockConfig,
      XDG_RUNTIME_DIR: join(tempHome, 'runtime'), XDG_CONFIG_HOME: join(tempHome, 'config'), XDG_DATA_HOME: join(tempHome, 'data'),
    });
    if (process.env.AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY) env.AGENT_BROWSER_STABLE_TIME_BINARY = process.env.AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY;
    mkdirSync(env.XDG_RUNTIME_DIR, { mode: 0o700 });
    this.context.env = env;
    this.store = join(agentHome, 'service', 'runtime.sqlite3');
  }

  async call(name, args) {
    const result = await this.client.send('tools/call', { name, arguments: args });
    const text = result.content.find((block) => block.type === 'text').text;
    assert(!result.isError, `${name} failed: ${text.slice(0, 600)}`);
    const reply = JSON.parse(text);
    assert.equal(reply.success, true, `${name} failed: ${text.slice(0, 600)}`);
    return reply.data;
  }

  async open(traceFile) {
    const command = ['mcp', 'serve'];
    this.client = traceFile
      ? await connect({ ...this.context.env, AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: 'strace' }, traceArguments(traceFile, [binary, ...command]), '2025-06-18')
      : await connect(this.context.env, command, '2025-06-18');
    this.task = await this.call('browser_open', { profile: 'click-cost', profileMode: 'existing', taskKey: 'click-cost', mode: 'automation', serviceName: 'agent-browser-benchmark', agentName: 'click-history-cost', taskName: 'Measure synthetic clicks', url: page });
  }

  async click() {
    await this.call('browser_click', { taskId: this.task.taskId, selector: '#go' });
    this.clicks++;
  }

  /** Only processes carrying this arm's private home or socket directory. */
  processes() {
    const { socketDir, tempHome } = this.context;
    return readdirSync('/proc').filter((pid) => /^\d+$/.test(pid) && Number(pid) !== process.pid).map(Number).filter((pid) => {
      try {
        return readFileSync(`/proc/${pid}/cmdline`, 'utf8').includes(tempHome)
          || readFileSync(`/proc/${pid}/environ`, 'utf8').split('\0').includes(`AGENT_BROWSER_SOCKET_DIR=${socketDir}`);
      } catch {
        return false;
      }
    });
  }

  async stop() {
    try {
      if (this.task) await this.call('browser_close', { taskId: this.task.taskId });
    } catch (error) {
      this.closeError = error.message;
    }
    this.task = null;
    this.client?.close();
    for (const signal of ['SIGTERM', 'SIGKILL']) {
      for (const pid of this.processes()) try { process.kill(pid, signal); } catch { /* already gone */ }
      for (let i = 0; i < 80; i++) {
        if (!this.processes().length) return;
        await sleep(100);
      }
    }
    throw new Error(`Processes remain for ${this.context.tempHome}`);
  }

  async prepare() {
    const created = parseJsonOutput((await runCli(this.context, ['--json', 'runtime', 'create', 'click-cost', '--browser-family', 'chrome'], 110_000)).stdout, 'runtime create');
    assert.equal(created.created, true);
    await this.open();
    await this.click();
    await this.stop();
    if (this.scale) addSyntheticHistory(this.store, this.scale);
    await this.open();
    this.clicks = 0;
    await this.click();
    this.host = Number(readFileSync(join(this.context.socketDir, 'runtime-host.pid'), 'utf8').trim());
    this.clients = this.processes().filter((pid) => {
      try { return readFileSync(`/proc/${pid}/cmdline`, 'utf8').includes('mcp\0serve'); } catch { return false; }
    });
    assert(this.clients.length > 0, 'MCP client process not found');
    this.documentBytes = sessionStateBytes(this.store);
  }

  /** Restart under strace, which follows the runtime host this client starts. */
  async storedBytes() {
    await this.stop();
    const file = join(this.context.tempHome, 'click.strace');
    await this.open(file);
    await this.click();
    const actions = {
      click: () => this.click(),
      fill: () => this.call('browser_command', { taskId: this.task.taskId, action: 'fill', params: { selector: '#text', value: 'sample' } }),
      evaluate: () => this.call('browser_command', { taskId: this.task.taskId, action: 'evaluate', params: { script: 'window.clicks' } }),
    };
    // strace resolves descriptor paths even when a short socket directory
    // alias was used to launch the runtime.
    const service = realpathSync(join(this.context.agentHome, 'service')) + '/';
    const measured = {};
    for (const [name, run] of Object.entries(actions)) {
      const samples = [];
      for (let i = 0; i < tracedClicks && !interrupted; i++) {
        samples.push(await storedBytesDuring(file, service, run));
      }
      measured[name] = summarize(samples);
    }
    // Nothing a click reads or rewrites may grow with use of the same browser.
    for (let i = 0; i < longUseClicks && !interrupted; i++) await this.click();
    const later = [];
    for (let i = 0; i < tracedClicks && !interrupted; i++) {
      later.push(await storedBytesDuring(file, service, actions.click));
    }
    measured.clickAfterLongUse = summarize(later);
    return measured;
  }

  usage() {
    const total = (pids) => pids.map(usage).reduce((sum, row) => Object.fromEntries(Object.keys(sum).map((key) => [key, sum[key] + row[key]])));
    return { host: usage(this.host), client: total(this.clients) };
  }
}

const quantile = (values, p) => [...values].sort((a, b) => a - b)[Math.max(0, Math.ceil(values.length * p) - 1)] ?? null;
/** In write-ahead mode only a checkpoint writes the main database file. */
function summarize(samples) {
  const total = (sample, side) => Object.values(sample[side]).reduce((sum, bytes) => sum + bytes, 0);
  const side = (name) => {
    const files = [...new Set(samples.flatMap((sample) => Object.keys(sample[name])))].sort();
    const totals = samples.map((sample) => total(sample, name));
    return {
      median: quantile(totals, 0.5), max: quantile(totals, 1),
      medianByFile: Object.fromEntries(files.map((file) => [file, quantile(samples.map((sample) => sample[name][file] ?? 0), 0.5)])),
    };
  };
  const checkpoint = (sample) => sample.written.database ?? 0;
  const [read, written] = [side('read'), side('written')];
  const ownWrites = quantile(samples.map((sample) => total(sample, 'written') - checkpoint(sample)), 1);
  return {
    actions: samples.length, read, written, checkpointCopyMax: quantile(samples.map(checkpoint), 1),
    maxWithoutCheckpointCopy: ownWrites, goalMet: samples.length > 0 && Math.max(read.max, ownWrites) <= storedByteGoal,
  };
}
const receipt = {
  schemaVersion: 'agent-browser.click-history-cost.v1',
  binarySha256: createHash('sha256').update(readFileSync(binary)).digest('hex'),
  browser: realpathSync(browser),
  clock: 'StableTime monotonic counter',
  limitation: 'Synthetic history and a headless browser. Desktop custody costs are measured separately. Elapsed time includes one clock request.',
  storedByteGoal, loadAverage: [], arms: [],
};
const load = () => receipt.loadAverage.push(readFileSync('/proc/loadavg', 'utf8').trim());
let clock;
const arms = [];
try {
  clock = await connect({ ...process.env, AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: process.env.AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY ?? 'stable-time' }, ['mcp', clockConfig], '2024-11-05');
  const now = async () => {
    const result = await clock.send('tools/call', { name: 'get_time', arguments: {} });
    const time = JSON.parse(result.content.find((block) => block.type === 'text').text);
    assert.equal(time.bound, 'finite', 'Reliable StableTime unavailable');
    return { epoch: time.epoch, ms: Number(BigInt(time.measurement.counter)) * 1000 / Number(time.measurement.frequency_hz) };
  };
  for (const scale of scales) arms.push(new Arm(scale));
  // Settle every arm before cleanup, even if one fails.
  const prepared = await Promise.allSettled(arms.map((arm) => arm.prepare()));
  for (const result of prepared) if (result.status === 'rejected') throw result.reason;
  load();
  const rows = new Map(arms.map((arm) => [arm, []]));
  for (let round = 0; round < samples && !interrupted; round++) {
    for (let i = 0; i < arms.length; i++) {
      const arm = arms[(round + i) % arms.length];
      const before = arm.usage();
      const start = await now();
      await arm.click();
      const end = await now();
      const after = arm.usage();
      assert.equal(start.epoch, end.epoch, 'StableTime epoch changed during a click');
      const change = (part) => Object.fromEntries(Object.keys(before[part]).map((key) => [key, after[part][key] - before[part][key]]));
      rows.get(arm).push({ elapsedMs: end.ms - start.ms, host: change('host'), client: change('client') });
    }
  }
  load();
  // Tracing slows a click, so it starts after every timed one.
  const traced = await Promise.allSettled(arms.map(async (arm) => {
    const reply = await arm.call('browser_command', { taskId: arm.task.taskId, action: 'evaluate', params: { script: 'window.clicks' } });
    assert.equal(reply.result, arm.clicks, 'Every click must land exactly once');
    arm.stored = await arm.storedBytes();
  }));
  for (const result of traced) if (result.status === 'rejected') throw result.reason;
  for (const arm of arms) {
    const all = rows.get(arm);
    const median = (pick) => quantile(all.map(pick), 0.5);
    const cost = (key) => ({ total: median((row) => row.host[key] + row.client[key]), host: median((row) => row.host[key]), client: median((row) => row.client[key]) });
    const elapsed = all.map((row) => row.elapsedMs);
    receipt.arms.push({
      historyScale: arm.scale, sessionStateBytes: arm.documentBytes, clicks: all.length,
      elapsedMs: { p50: quantile(elapsed, 0.5), p90: quantile(elapsed, 0.9), max: quantile(elapsed, 1) },
      medianPerClick: { cpuMs: cost('cpuMs'), bytesRead: cost('bytesRead'), bytesWritten: cost('bytesWritten') },
      storedBytesPerAction: arm.stored, recordSizes: sessionRecordSizes(arm.store),
      clickInputRecordSizes: clickInputRecordSizes(arm.store, arm.task.taskId),
    });
  }
  const [fresh] = receipt.arms;
  receipt.addedByHistory = receipt.arms.slice(1).map((arm) => ({
    historyScale: arm.historyScale, elapsedP50Ms: arm.elapsedMs.p50 - fresh.elapsedMs.p50,
    ...Object.fromEntries(Object.keys(fresh.medianPerClick).map((key) => [key, arm.medianPerClick[key].total - fresh.medianPerClick[key].total])),
  }));
  assert(!interrupted, 'Interrupted before all clicks were measured');
  const result = clickCostResult(receipt.arms);
  receipt.overGoal = result.overGoal;
  assert.equal(result.exitCode, 0, 'Missing stored action measurements');
  receipt.measurementCompleted = true;
} catch (error) {
  receipt.measurementCompleted = false;
  receipt.error = error.message;
  process.exitCode = 1;
} finally {
  clock?.close();
  receipt.cleanup = await Promise.all(arms.map(async (arm) => {
    try {
      await arm.stop();
      arm.context.cleanupTempHome();
      return { historyScale: arm.scale, clean: true, closeError: arm.closeError };
    } catch (error) {
      process.exitCode = 1;
      return { historyScale: arm.scale, clean: false, error: error.message };
    }
  }));
  console.log(JSON.stringify(receipt, null, 2));
}
