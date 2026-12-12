#!/usr/bin/env node
/** Synthetic MCP-to-native-viewer acceptance against an explicitly prepared private provider. */
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, mkdirSync, writeFileSync, existsSync, realpathSync } from 'node:fs';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { createServer as httpServer, request as httpRequest } from 'node:http';
import { createServer as httpsServer } from 'node:https';
import { connect } from 'node:net';
import { randomUUID, createHash } from 'node:crypto';
import { chromium } from 'playwright';
import { createSmokeContext, createMcpStdioClient } from './smoke-utils.js';
import {
  createBoundViewerOutageProbe,
  paintAt,
  exerciseBoundViewerOutage,
  measureHandoffLinkPaint,
} from './smoke-bound-viewer-outage.js';
import { measureMatchedViewerInput } from './smoke-matched-viewer-input.js';
import { exerciseHandoffAdmission } from './lib/fixture-handoff-admission.js';
const measureAdmission = process.env.AGENT_BROWSER_SMOKE_HANDOFF_ADMISSION === '1';
const outage = process.env.AGENT_BROWSER_SMOKE_BOUND_VIEWER_OUTAGE === '1';
const cdpFree = outage && process.env.AGENT_BROWSER_SMOKE_CDP_FREE === '1';
const measureSelection = process.env.AGENT_BROWSER_SMOKE_DASHBOARD_SELECTION === '1';
const measurePicker = process.env.AGENT_BROWSER_SMOKE_BROWSER_PICKER === '1';
const dashboardWorkflow = measureSelection || measurePicker;
const forceHttp = process.env.AGENT_BROWSER_SMOKE_FORCE_HTTP === '1';
const transport = { webSocketUpgrades: 0, refusedUpgrades: 0, httpTunnelWrites: 0 };
const ownerPort = Number(process.env.AGENT_BROWSER_SMOKE_OWNER_PORT || 55445);
const probe = outage ? createBoundViewerOutageProbe() : null;
let ownerAvailable = true;
const ownerRequests = [];
let forwardedOwnerRequests = 0;
const ownerProxy = outage
  ? httpServer((req, res) => {
    if (!ownerAvailable) {
      ownerRequests.push({
        method: req.method,
        operation: new URL(req.url, 'http://localhost').pathname.split('/').at(-1),
      });
      res.writeHead(503).end();
      return;
    }
    forwardedOwnerRequests++;
    const upstream = httpRequest({
      hostname: '127.0.0.1',
      port: 55447,
      method: req.method,
      path: req.url,
      headers: req.headers,
    }, (reply) => {
      res.writeHead(reply.statusCode, reply.headers);
      reply.pipe(res);
    });
    upstream.on('error', () => res.writeHead(503).end());
    res.once('close', () => upstream.destroy());
    req.pipe(upstream);
  })
  : null;
const root = process.env.AGENT_BROWSER_SMOKE_NATIVE_FIXTURE_HOME;
assert(root, 'Pin the private synthetic native provider fixture home');
assert(
  /^instance = "(?:p238fixture|rv283fixture)"$/m.test(readFileSync(`${root}/config.toml`, 'utf8')),
  'Use the dedicated synthetic provider'
);
const binary = process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD;
assert(binary, 'Pin the candidate executable');
const chrome = process.env.AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE;
assert(chrome, 'Pin the reviewed Linux browser executable');
process.env.AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD = binary;
const context = createSmokeContext({ prefix: 'p238-native-task-', sessionPrefix: 'p238' });
const env = Object.fromEntries(
  Object.entries(context.env).filter(
    ([k]) => !k.startsWith('AGENT_BROWSER_') && !k.startsWith('XDG_')
  )
);
Object.assign(env, {
  // The disposable HOME isolates browser state; the installed time client
  // still needs its configured service endpoint for real focus and TTL checks.
  AGENT_BROWSER_STABLE_TIME_CLIENT: process.env.AGENT_BROWSER_STABLE_TIME_CLIENT
    || `${process.env.HOME}/.local/share/stable-time/client.json`,
  ...(process.env.AGENT_BROWSER_STABLE_TIME_BINARY
    ? { AGENT_BROWSER_STABLE_TIME_BINARY: process.env.AGENT_BROWSER_STABLE_TIME_BINARY } : {}),
  AGENT_BROWSER_HOME: context.agentHome,
  AGENT_BROWSER_SOCKET_DIR: context.socketDir,
  AGENT_BROWSER_RUNTIME_HOST: '1',
  AGENT_BROWSER_EXECUTABLE_PATH: chrome,
  AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD: binary,
  AGENT_BROWSER_PUBLIC_ORIGIN: 'https://browser.p238.test:55440',
  AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN: measurePicker ? 'https://browser.p238.test:55440' : 'https://native.p238.test:55440',
  AGENT_BROWSER_REMOTE_VIEW_ORIGIN: 'http://127.0.0.1:55444',
  AGENT_BROWSER_REMOTE_VIEW_POOL: 'p238',
  AGENT_BROWSER_REMOTE_VIEW_APPLICATION: 'agent-browser',
  AGENT_BROWSER_REMOTE_VIEW_DESKTOP_COUNT: '1',
  XDG_RUNTIME_DIR: `${context.tempHome}/runtime`,
  XDG_CONFIG_HOME: `${context.tempHome}/config`,
  XDG_DATA_HOME: `${context.tempHome}/data`,
});
if (existsSync(`${root}/runtime/fixture-control.token`)) {
  env.AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE = `${root}/runtime/fixture-control.token`;
  env.AGENT_BROWSER_NATIVE_HANDOFF_TOKEN_FILE = `${root}/runtime/fixture-owner.token`;
}
mkdirSync(env.XDG_RUNTIME_DIR, { mode: 0o700 });
context.env = env;
const cookie = `p238_session=${randomUUID()}`;
const dashboardCookie = `cooper_authelia_session=${randomUUID()}`;
let inventoryBlocked = false;
let inventoriesDuringSelection = 0;
let maintenanceInventories = 0;
const selectionProviderTimes = new Map();
const providerProxy = measureSelection && httpServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
  const operation = inventoryBlocked && req.url === '/v1/consumer'
    ? JSON.parse(body).request?.operation : undefined;
  if (operation) {
    const start = process.hrtime.bigint();
    res.once('finish', () => {
      if (!selectionProviderTimes.has(operation)) selectionProviderTimes.set(operation, []);
      selectionProviderTimes.get(operation).push(Number(process.hrtime.bigint() - start) / 1e6);
    });
  }
  if (operation === 'inventory') {
    if (req.headers["x-agent-browser-operation"] === "pool-maintenance") maintenanceInventories++;
    else inventoriesDuringSelection++;
    res.writeHead(503).end();
    return;
  }
  const upstream = httpRequest({
    host: '127.0.0.1', port: 55444, path: req.url, method: req.method, headers: req.headers,
  }, reply => {
    res.writeHead(reply.statusCode, reply.headers);
    reply.pipe(res);
  });
  upstream.on('error', () => res.writeHead(502).end());
  upstream.end(body);
});
const secret = readFileSync(`${root}/ingress.secret`, 'utf8').trim();
const authenticated = (h) =>
  h.cookie
    ?.split(';')
    .map((x) => x.trim())
    .includes(cookie);
const auth = httpServer((req, res) => {
  if (!authenticated(req.headers) && !(dashboardWorkflow && req.headers.cookie === dashboardCookie)) {
    res.writeHead(401);
    res.end();
    return;
  }
  const dashboard = dashboardWorkflow && req.headers.cookie === dashboardCookie;
  res.writeHead(dashboard ? 200 : 204, { 'Remote-User': 'p238-operator' });
  res.end();
});
function headers(req, native) {
  const h = { ...req.headers };
  for (const key of [
    'remote-user',
    'x-remote-view-proxy-secret',
    'x-forwarded-user',
    'x-auth-request-user',
    'x-remote-user',
  ])
    delete h[key];
  if (native) {
    h['remote-user'] = 'p238-operator';
    h['x-remote-view-proxy-secret'] = secret;
  }
  return h;
}
// The deployed workspace exposes the native inventory, numbered desktop, and
// viewer assets on the dashboard origin. Reproduce that ingress for the picker.
function isWorkspaceViewerRequest(req) {
  return measurePicker && req.headers.host === 'browser.p238.test:55440'
    && /^\/(?:\d+(?:[/?]|$)|api\/v1\/|assets\/|guacamole\/)/.test(req.url);
}
function allowsNativeRequest(req) {
  return authenticated(req.headers)
    || (isWorkspaceViewerRequest(req) && req.headers.cookie === dashboardCookie);
}
const edge = httpsServer(
  { key: readFileSync(`${root}/tls.key`), cert: readFileSync(`${root}/tls.crt`) },
  (req, res) => {
    const native = req.headers.host === 'native.p238.test:55440' || isWorkspaceViewerRequest(req);
    if (native && !allowsNativeRequest(req)) {
      res.writeHead(401);
      res.end('Native fixture authentication required');
      return;
    }
    if (native && req.url.startsWith('/guacamole/tunnel?write')) transport.httpTunnelWrites++;
    const upstream = httpRequest(
      {
        hostname: '127.0.0.1',
        port: native ? 55441 : ownerPort,
        path: req.url,
        method: req.method,
        headers: headers(req, native),
      },
      (reply) => {
        res.writeHead(reply.statusCode, reply.headers);
        reply.pipe(res);
      }
    );
    upstream.on('error', () => {
      if (!res.headersSent && !res.destroyed) {
        res.writeHead(502);
        res.end('Fixture upstream unavailable');
      }
    });
    res.once('close', () => upstream.destroy());
    req.pipe(upstream);
  }
);
edge.on('upgrade', (req, socket, head) => {
  if ((req.headers.host !== 'native.p238.test:55440' && !isWorkspaceViewerRequest(req)) || !allowsNativeRequest(req)) {
    socket.end('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n');
    return;
  }
  if (req.url.includes('guacamole')) {
    if (forceHttp) {
      transport.refusedUpgrades++;
      socket.end('HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n');
      return;
    }
    transport.webSocketUpgrades++;
  }
  const upstream = connect(55441, '127.0.0.1', () => {
    const lines = Object.entries(headers(req, true))
      .map(([k, v]) => `${k}: ${v}`)
      .join('\r\n');
    upstream.write(`${req.method} ${req.url} HTTP/1.1\r\n${lines}\r\n\r\n`);
    if (head.length) upstream.write(head);
    socket.pipe(upstream);
    upstream.pipe(socket);
  });
  upstream.on('error', () => socket.destroy());
  socket.on('error', () => upstream.destroy());
});
const listen = (server, port) =>
  new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, '127.0.0.1', resolve);
  });
const ownedProcesses = () =>
  readdirSync('/proc')
    .filter((p) => /^\d+$/.test(p) && Number(p) !== process.pid)
    .flatMap((p) => {
      try {
        const stat = readFileSync(`/proc/${p}/stat`, 'utf8');
        const start = stat.slice(stat.lastIndexOf(')') + 2).split(' ')[19];
        const owned = (
          readFileSync(`/proc/${p}/environ`)
            .toString()
            .split('\0')
            .includes(`AGENT_BROWSER_HOME=${context.agentHome}`) ||
          readFileSync(`/proc/${p}/cmdline`)
            .toString()
            .replaceAll('\0', ' ')
            .includes(`--user-data-dir=${context.agentHome}/`)
        );
        return owned ? [{pid: Number(p), identity: p + ':' + start}] : [];
      } catch {
        return [];
      }
    });
const processes = () => ownedProcesses().map(({pid}) => pid);
const signalOwned = (operation, tasks) => execFileSync('/usr/bin/python3', [
  fileURLToPath(new URL('./viewer-fixture-signals.py', import.meta.url)),
  operation, ...tasks.map(({identity}) => identity),
]);
let client, backend, viewer, task, peer;
const evidence = {
  candidateExecutable: binary,
  candidateSha256: createHash('sha256').update(readFileSync(binary)).digest('hex'),
  scope:
    'isolated native viewer fixture; local trusted proxy authentication, not production Authelia',
};
const call = async (name, args) => {
  const r = await client.send('tools/call', { name, arguments: args });
  const v = JSON.parse(r.content.find((c) => c.type === 'text').text);
  assert.equal(v.success, true, JSON.stringify(v));
  return v.data;
};
workflow: try {
  if (measureSelection) {
    await listen(providerProxy, 0);
    env.AGENT_BROWSER_REMOTE_VIEW_ORIGIN = 'http://127.0.0.1:' + providerProxy.address().port;
    env.AGENT_BROWSER_DEBUG = '1';
  }
  if (outage) {
    await listen(ownerProxy,ownerPort);
    await listen(probe.receiver,55448);
  }
  await listen(auth, 55446);
  await listen(edge, 55440);
  if (dashboardWorkflow) {
    const stream = await promisify(execFile)(binary, ['--json', 'stream', 'enable'], {env, timeout: 30000});
    const port = JSON.parse(stream.stdout).data.port;
    assert(Number.isInteger(port) && port > 0);
    env.AGENT_BROWSER_DASHBOARD_BACKEND_PORT = String(port);
  }
  backend = spawn(binary, [], {
    env: {
      ...env,
      AGENT_BROWSER_DASHBOARD: '1',
      AGENT_BROWSER_DASHBOARD_BACKEND_ONLY: '1',
      ...(dashboardWorkflow && {
        AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL: 'http://127.0.0.1:55446/api/authz/forward-auth',
        AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL: 'https://browser.p238.test:55440/',
        AGENT_BROWSER_DASHBOARD_INGRESS_USERS: '{"p238-operator":"admin"}',
      }),
      AGENT_BROWSER_DASHBOARD_PORT: outage ? '55447' : String(ownerPort),
    },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  backend.stderr.on('data', (b) => writeFileSync(`${root}/backend-stderr.log`, b, { flag: 'a' }));
  client = createMcpStdioClient({ context, args: ['mcp', 'serve'], onFatal: () => {} });
  await client.send('initialize', {
    protocolVersion: '2025-06-18',
    capabilities: {},
    clientInfo: { name: 'p238-native-fixture', version: '0' },
  });
  client.notify('notifications/initialized');
  if (measurePicker) {
    const {exerciseInstalledBrowserPicker} = await import('./lib/fixture-installed-browser-picker.js');
    evidence.targetMode = 'cdp_free';
    evidence.browserPicker = await exerciseInstalledBrowserPicker({
      chrome, env, cookie, dashboardCookie, probe, processes,
      onAllocated: result => { task = result; },
    });
    break workflow;
  }
  task = await call('browser_open', {
    ...(cdpFree ? {mode:'manual_login'} : {}),
    profile: 'native-fixture',
    profileMode: 'persistent',
    taskKey: 'alice',serviceName:'HumanHandoffFixture',agentName:'SourceRegression',taskName:'Alice assistance',
    url: outage ? 'http://127.0.0.1:55448/' : 'data:text/html,<title>P238 native input</title><button id="continue" onclick="document.title=String(Number(this.dataset.clicks||0)+1);this.dataset.clicks=document.title">Continue</button><textarea aria-label="Draft" id="draft" style="width:100vw;height:100vh;font-size:32px;box-sizing:border-box"></textarea>',
  });
  evidence.task = task;
  console.log('Native browser task opened');
  if (!outage || measureAdmission) {
    peer = await call('browser_open', {
      profile: 'native-fixture',
      profileMode: 'persistent',
      taskKey: 'bob',serviceName:'HumanHandoffFixture',agentName:'SourceRegression',taskName:'Bob preservation',
      url: 'data:text/html,<title>P238 peer</title><input id="draft" aria-label="Draft">',
    });
    assert.equal(peer.browserId, task.browserId);
    assert.notEqual(peer.tabId, task.tabId);
    await call('browser_fill', {
      taskId: peer.taskId,
      selector: '#draft',
      value: 'Bob untouched draft',
    });
    evidence.peer = peer;
  }
  if (measureSelection) {
    const mode = await call('browser_command', { taskId: task.taskId, action: 'mode' });
    assert.equal(mode.mode, 'cdp');
    evidence.targetMode = mode.mode;
    peer = await call('browser_open', {
      profile: 'native-fixture', profileMode: 'persistent', taskKey: 'bob',
      serviceName:'HumanHandoffFixture', agentName:'SourceRegression', taskName:'Bob selection',
      url:'http://127.0.0.1:55448/',
    });
    assert.equal(peer.browserId, task.browserId);
    assert.notEqual(peer.tabId, task.tabId);
    inventoryBlocked = true;
    async function measureSelections(args) {
      const measurement = spawn('/usr/bin/python3', ['cli/tests/paired_dashboard_selection.py', ...args], {
        stdio: ['pipe', 'inherit', 'inherit'],
      });
      const done = new Promise((resolve, reject) => {
        measurement.once('error', reject);
        measurement.once('exit', resolve);
      });
      measurement.stdin.end(JSON.stringify({home: context.agentHome, cookie: dashboardCookie, tasks: [task, peer]}));
      return done;
    }
    assert.equal(await measureSelections(['--connected']), 0);
    const connectedAssignmentReads = selectionProviderTimes.get('observe_assignment')?.length ?? 0;
    assert.ok(connectedAssignmentReads <= 4,
      `Two connected selections made ${connectedAssignmentReads} assignment reads`);
    selectionProviderTimes.clear();
    const status = await measureSelections([]);
    inventoryBlocked = false;
    const providerTimings = Object.fromEntries([...selectionProviderTimes].map(([name, times]) => {
      times.sort((a, b) => a - b);
      return [name, {count: times.length, p95Ms: times[Math.ceil(times.length * 0.95) - 1],
        maximumMs: times[times.length - 1]}];
    }));
    evidence.dashboardSelection = {status, inventoriesDuringSelection, maintenanceInventories, connectedAssignmentReads, providerTimings};
    assert.equal(status, 0);
    assert.equal(inventoriesDuringSelection, 0);
    break workflow;
  }
  if (measureAdmission) {
    evidence.handoffAdmission = await exerciseHandoffAdmission({task, call, context, probe});
  }
  if (cdpFree) {
    assert.equal(task.mode, 'manual_login');
    assert.equal(task.operatorVisible.state, 'ready');
    const browserArgs = processes().map((pid) => {
      try {
        return readFileSync('/proc/' + pid + '/cmdline', 'utf8').split('\0');
      } catch {
        return [];
      }
    });
    const browsers = browserArgs.filter((argv) =>
      argv.some((arg) => arg.startsWith('--user-data-dir=' + context.agentHome + '/')) &&
      !argv.some((arg) => arg.startsWith('--type='))
    );
    assert(browsers.length > 0);
    assert(browsers.every((argv) => argv.every((arg) => !arg.startsWith('--remote-debugging'))));
    evidence.targetMode = 'cdp_free';
  }
  if (outage && !evidence.targetMode) {
    const mode = await call('browser_command', { taskId: task.taskId, action: 'mode' });
    assert.equal(mode.mode, 'cdp');
    evidence.targetMode = mode.mode;
  }
  const arrow = async (operation) =>
    (await call('browser_control', { taskId: task.taskId, operation })).automationInputEnabled;
  const cases = [];
  for (const enabled of outage ? [] : [false, true]) {
    assert.equal(await arrow(enabled ? 'enable_automation' : 'block_automation'), enabled);
    for (const eye of ['view', 'interactive']) {
      const result = await call('browser_handoff', { taskId: task.taskId, interaction: eye });
      assert.equal(result.interaction.automationInputEnabled, enabled);
      assert.equal(result.interaction.automationPaused, !enabled);
      cases.push({eye, enabled, url:result.handoffUrl});
    }
  }
  const handoff = await call('browser_handoff', {taskId:task.taskId});
  assert.equal(handoff.operatorVisible.state, 'ready');
  assert(handoff.handoffUrl.startsWith('https://browser.p238.test:55440/remote-view/'));
  evidence.handoff = handoff;
  console.log('Complete ready handoff returned');
  viewer = await chromium.launch({
    executablePath: chrome,
    headless: process.env.AGENT_BROWSER_SMOKE_OPERATOR_DISPLAY !== '1',
    env,
    args: [
      '--no-sandbox',
      '--no-proxy-server',
      '--host-resolver-rules=MAP browser.p238.test 127.0.0.1, MAP native.p238.test 127.0.0.1',
    ],
  });
  const viewing = await viewer.newContext({
    ignoreHTTPSErrors: true,
    viewport: { width: 1400, height: 1000 },
  });
  const operatorCookies = [
    {
      name: 'p238_session',
      value: cookie.split('=')[1],
      domain: 'native.p238.test',
      path: '/',
      secure: true,
      httpOnly: true,
    },
  ];
  await viewing.addCookies(operatorCookies);
  const page = await viewing.newPage();
  page.on('pageerror', (e) => console.error('Native viewer script error:', e.message));
  page.on('response', (r) => {
    if (r.status() >= 400)
      console.error('Native HTTP failure', new URL(r.url()).pathname, r.status());
  });
  page.on('requestfailed', (r) =>
    console.error('Native request failed', new URL(r.url()).pathname, r.failure()?.errorText)
  );
  if (outage && !measureAdmission) {
    evidence.handoffLinkFirstVisibleFrame = await measureHandoffLinkPaint(page, handoff.handoffUrl);
  } else {
    await page.goto(handoff.handoffUrl, { waitUntil: 'domcontentloaded', timeout: 30000 });
  }
  assert.equal(new URL(page.url()).hostname, 'native.p238.test');
  evidence.viewerUrl = page.url();
  try {
    await page.waitForFunction(
      () =>
        document.querySelector('#connection-status')?.dataset.state === 'connected' ||
        document.querySelector('#connection-status')?.textContent?.trim() === 'Connected',
      {},
      { timeout: 30000 }
    );
  } catch (e) {
    console.error('Native viewer state', await page.locator('body').innerText());
    await page.screenshot({ path: `${root}/synthetic-viewer-failure.png` });
    throw e;
  }
  if (measureAdmission) {
    await paintAt(page, [25, 135, 70], 15000);
    const original = await call('browser_command', {taskId:task.taskId, action:'task_operation',
      params:{requestId:evidence.handoffAdmission.originalRequest}});
    assert.equal(original.operation.state, 'uncertain');
    assert.equal(original.operation.retryAllowed, false);
    assert.deepEqual(probe.events.map(event => event.type), ['click']);
    const preservedPeer = await call('browser_snapshot', {taskId:peer.taskId});
    assert(JSON.stringify(preservedPeer).includes('Bob untouched draft'));
    evidence.handoffAdmission.operatorSawOriginalPage = true;
    evidence.handoffAdmission.peerPreserved = true;
    evidence.handoffAdmission.originalEffectCount = probe.events.length;
    break workflow;
  }
  if (outage) {
    if (process.env.AGENT_BROWSER_SMOKE_MATCHED_INPUT === '1') {
      const native = new URL(page.url());
      native.search = '';
      native.hash = '';
      const entries = { direct: native.href, handoff: handoff.handoffUrl };
      evidence.matchedFirstFrames = {};
      // Warm the common server equally. Each entry gets a fresh browser context
      // with the same authenticated operator and no inherited viewer cache.
      const order = forceHttp ? ['handoff', 'direct'] : ['direct', 'handoff'];
      for (const entry of order) {
        const fresh = await viewer.newContext({
          ignoreHTTPSErrors: true, viewport: { width: 1400, height: 1000 },
        });
        try {
          await fresh.addCookies(operatorCookies);
          evidence.matchedFirstFrames[entry] = await measureHandoffLinkPaint(
            await fresh.newPage(), entries[entry],
          );
        } finally {
          await fresh.close();
        }
      }
      await page.bringToFront();
      evidence.matchedViewerInput = await measureMatchedViewerInput({
        page, chrome, env, root, events: probe.events, owned: ownedProcesses(),
      });
    } else evidence.boundViewerOutage = await exerciseBoundViewerOutage({
      page,
      viewing,
      events: probe.events,
      cut: async () => {
        assert(forwardedOwnerRequests > 0, 'The owner must participate in initial binding');
        evidence.ownerRequestsBeforeOutage = forwardedOwnerRequests;
        const executable = realpathSync(binary);
        const agentTasks = ownedProcesses().filter(({pid}) => {
          try { return realpathSync('/proc/' + pid + '/exe') === executable; }
          catch { return false; }
        });
        const agentPids = agentTasks.map(({pid}) => pid);
        assert(agentPids.includes(backend.pid), 'The public handoff backend must be in the outage');
        assert(agentPids.some(pid =>
          readFileSync('/proc/' + pid + '/cmdline').toString().split('\0').includes('mcp')
        ), 'The task MCP process must be in the outage');
        ownerAvailable = false;
        const restore = () => {
          try {
            signalOwned('CONT', agentTasks);
          } finally {
            ownerAvailable = true;
          }
        };
        try {
          signalOwned('STOP', agentTasks);
          for (let i = 0; i < 50; i++) {
            if (agentPids.every(pid => /^State:\s+T/m.test(readFileSync('/proc/' + pid + '/status', 'utf8')))) {
              evidence.backendSuspended = true;
              evidence.suspendedAgentProcesses = agentPids.length;
              return { attempts: ownerRequests, restore };
            }
            await new Promise(resolve => setTimeout(resolve, 10));
          }
          throw Error('One or more private Agent Browser processes did not stop');
        } catch (error) {
          restore();
          throw error;
        }
      },
    });
    evidence.transport = transport;
    const expectedTransport = forceHttp
      ? transport.refusedUpgrades > 0 && transport.httpTunnelWrites > 0 && transport.webSocketUpgrades === 0
      : transport.webSocketUpgrades > 0 && transport.httpTunnelWrites === 0;
    assert(expectedTransport, JSON.stringify(transport));
  } else {
    let clicks = 0;
    for (const {eye, enabled, url} of cases) {
      assert.equal(await arrow(enabled ? 'enable_automation' : 'block_automation'), enabled);
      for (const stage of ['navigation', 'reconnect']) {
        if (stage === 'navigation') await page.goto(url);
        else await page.reload();
        await page.locator('#connection-status[data-state="connected"]').waitFor();
        const eyeButton = page.locator('#view-only');
        const passive = eye === 'view';
        if (stage === 'navigation' && (await eyeButton.getAttribute('aria-pressed') === 'true') !== passive) {
          await eyeButton.click();
          const confirm = page.getByRole('button', {name:'Take control', exact:true});
          if (await confirm.isVisible()) await confirm.click();
        }
        await page.waitForFunction((v) => document.querySelector('#view-only')?.getAttribute('aria-pressed') === String(v), passive);
        assert.equal(await arrow('automation_status'), enabled);
        if (enabled) {
          await call('browser_click', {taskId:task.taskId, selector:'#continue'});
          clicks++;
        } else {
          const rejected = await client.send('tools/call', {name:'browser_click', arguments:{taskId:task.taskId, selector:'#continue'}});
          assert.match(JSON.stringify(rejected), /automation_input_blocked/);
        }
        const title = await call('browser_command', {taskId:task.taskId, action:'title', params:{}});
        assert.equal(title.title, clicks === 0 ? 'P238 native input' : String(clicks));
        assert.equal(await arrow('automation_status'), enabled);
      }
    }
    evidence.eyeArrowCases = cases.map(({eye,enabled}) => ({eye,enabled}));
    const surface = page.locator('#desktop-surface');
    const box = await surface.boundingBox();
    assert(box);
    await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    await page.keyboard.type('P238 human viewer input');
    await page.waitForTimeout(800);
    await page.locator('#view-only').click();
    await page.waitForFunction(() => document.getElementById('view-only').getAttribute('aria-pressed') === 'true');
    const continued = await call('browser_continue', { taskId: task.taskId });
    assert.equal(continued.taskId, task.taskId);
    assert.equal(continued.browserId, task.browserId);
    assert.equal(continued.tabId, task.tabId);
    assert.equal(continued.url, task.url);
    const snapshot = await call('browser_snapshot', { taskId: task.taskId });
    assert(
      JSON.stringify(snapshot).includes('P238 human viewer input'),
      'native viewer input must survive continuation'
    );
    evidence.continued = continued;
    evidence.inputConfirmed = true;
    console.log('Native viewer input survived same-task continuation');
    const peerPage = await call('browser_snapshot', { taskId: peer.taskId });
    assert(JSON.stringify(peerPage).includes('Bob untouched draft'));
    await call('browser_close', { taskId: task.taskId });
    task = null;
    const survivingPeer = await call('browser_snapshot', { taskId: peer.taskId });
    assert(JSON.stringify(survivingPeer).includes('Bob untouched draft'));
    evidence.peerPreserved = true;
    console.log('Native handoff and Alice close preserve Bob');
  }
} finally {
  for (const ownedTask of [task, peer])
    if (ownedTask && client) {
      try {
        await call('browser_close', { taskId: ownedTask.taskId });
      } catch (e) {
        console.error('Scoped task close:', e.message);
      }
    }
  const cleanupErrors = [];
  const attempt = async (action) => {
    try {
      await action();
    } catch (error) {
      cleanupErrors.push(error);
    }
  };
  const closeServer = (server) => attempt(async () => {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  });
  inventoryBlocked = false;
  if (providerProxy) await closeServer(providerProxy);
  await attempt(() => viewer?.close());
  if (outage) {
    evidence.receiverPageLoads=probe.pageLoads.length;
    evidence.receiverEvents = probe.events.map(event=>event.type);
    await Promise.all([ownerProxy, probe.receiver].map(closeServer));
  }
  await attempt(() => client?.close());
  await attempt(() => backend?.kill('SIGTERM'));
  await Promise.all([edge, auth].map(closeServer));
  await attempt(() => signalOwned('TERM', ownedProcesses()));
  const deadline = Date.now() + 5000;
  while (processes().length && Date.now() < deadline) await new Promise((r) => setTimeout(r, 50));
  evidence.ownedProcessResidue = processes();
  writeFileSync(outage ? `${root}/bound-outage-${evidence.targetMode || "startup"}-${process.pid}.json` : `${root}/acceptance-evidence.json`, JSON.stringify(evidence, null, 2), {
    mode: 0o600,
  });
  assert.equal(evidence.ownedProcessResidue.length, 0);
  context.cleanupTempHome();
  if (cleanupErrors.length) throw new AggregateError(cleanupErrors, 'Fixture cleanup failed');
  console.log('Task fixture residue: zero');
}
