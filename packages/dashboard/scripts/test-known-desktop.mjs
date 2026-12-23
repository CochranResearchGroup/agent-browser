import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { resolve } from 'node:path';
import { chromium } from 'playwright';

const build = resolve(process.argv[2] ?? 'packages/dashboard/out');
const slots = [23, 1];
const titles = ['LinkedIn fixture', 'Auth Receipts fixture'];
const browsers = {}, sessions = {}, tabs = {}, desktops = [];
for (const [i, slot] of slots.entries()) {
  const id = 'browser:' + slot, session = 'session-' + slot, tab = 'tab-' + slot, pid = 1000 + slot;
  const desktopId = '11111111-1111-4111-8111-' + String(slot).padStart(12, '0');
  browsers[id] = { id, profileId: session, pid, state: 'reported', activeSessionIds: [session], presence: { state: 'live' },
    desktop: { desktop_id: desktopId, generation: 9, friendly_route_label: 'Fixture' } };
  sessions[session] = { id: session, name: session, profileId: session, browserId: id, currentTabId: tab };
  tabs[tab] = { id: tab, targetId: 'target-' + slot, browserId: id, sessionId: session, title: titles[i],
    presence: { state: 'live' }, url: 'about:blank', createdAtMs: 1 };
  desktops.push({ desktopId, slot, generation: 14, displayName: 'Fixture', windows: [{ id: slot, pid, class: 'Chrome', title: titles[i] }] });
}
let holdViewer = false, releaseViewer;
let arrivalTest = false, releaseDiscovery;
let partialDiscovery = false, rejectHandoff = true, discoveryReads = 0;
const arrivalRequests = [];
const heldFocus = [], requests = [], pendingInventory = [];
const heldPaths = new Set();
let currentFocusReceived;
const currentFocus = new Promise(done => { currentFocusReceived = done; });
let renewalReceived;
const renewal = new Promise(done => { renewalReceived = done; });
const expiredFocus = {success:false, error:'operator_focus_authority_unproven: signed focus request expired'};
const server = createServer(async (req, res) => {
  const path = new URL(req.url, 'http://localhost').pathname;
  function json(value) { res.setHeader('content-type', 'application/json'); res.end(JSON.stringify(value)); }
  if (path === '/api/dashboard-auth/status') return json({ authenticated: true, user: { username:'fixture', displayName:'Fixture', role:'operator', authenticationSource:'ingress' } });
  if (path === '/api/service/request') {
    let raw = ''; for await (const part of req) raw += part;
    const command = JSON.parse(raw);
    if (arrivalTest) {
      arrivalRequests.push(command.action);
      if (command.action === 'remote_view_open') {
        if (partialDiscovery && rejectHandoff) { res.statusCode = 400; return json({success:false,error:'fixture_handoff_unavailable'}); }
        heldFocus.push(() => json({success:true,data:{handoffId:'fixture',operatorVisible:{state:'ready'},handoffUrl:'/remote-view/fixture'}}));
        return;
      }
      return json({success:true,data:{}});
    }
    requests.push(command);
    if (requests.length === 4) {
      renewalReceived(command);
      return json(expiredFocus);
    }
    if (requests.length === 3) currentFocusReceived(command);
    heldFocus.push((result = { success: true, data: {} }) => json(result));
    return;
  }
  if (path === '/api/service/status' || path === '/api/v1/desktops/browser-windows') {
    if (arrivalTest && path.includes('browser-windows')) {
      if (partialDiscovery) {
        if (++discoveryReads === 1 || (!rejectHandoff && !arrivalRequests.includes('remote_view_open'))) return json({source:'remote-view-native-windows', schemaVersion:1, observedAtMs:Date.now(), observationAgeMs:0, unverifiedDesktopCount:1, desktops:[]});
      } else await new Promise(done => { releaseDiscovery = done; });
    }
    if (!arrivalTest && requests.length) { heldPaths.add(path); pendingInventory.push(() => json({})); return; }
    if (path.includes('browser-windows')) return json({ source:'remote-view-native-windows', schemaVersion:1, observedAtMs:Date.now(), observationAgeMs:0, unverifiedDesktopCount:0, desktops });
    return json({ success:true, data:{ browserRuntime:{ state:'available', workspace:{ schemaVersion:'agent-browser.managed-workspace.v1', source:'managed-owner', observedAtMs:Date.now(), observationAgeMs:0, browsers, sessions, tabs } } } });
  }
  if (path.startsWith('/api/')) return json({});
  if (path === '/remote-view/fixture') { res.writeHead(303,{location:'/23?workspace=true'}); return res.end(); }
  if (slots.some(slot => path === '/' + slot)) {
    res.setHeader('content-type','text/html');
    if (holdViewer) {
      releaseViewer = () => { res.statusCode = 503; res.end('<p>Desktop temporarily unavailable</p>'); };
      return;
    }
    return res.end('<body id="viewer" data-workspace="true"><span id="connection-status" data-state="connected"></span><canvas></canvas><script>window.RemoteViewWorkspace={isConnected:()=>document.getElementById("connection-status").dataset.state==="connected"};requestAnimationFrame(()=>{document.querySelector("canvas").getContext("2d").fillRect(0,0,1,1); parent.postMessage({paint: location.pathname},location.origin)})</script>');
  }
  try {
    const file = path === '/' ? 'index.html' : '.' + path;
    const bytes = await readFile(resolve(build, file));
    res.setHeader('content-type',path === '/' ? 'text/html' : path.endsWith('.js') ? 'application/javascript' : path.endsWith('.css') ? 'text/css' : 'application/octet-stream');
    res.end(bytes);
  } catch { res.writeHead(404); res.end(); }
});
await new Promise(done => server.listen(0,'127.0.0.1', done));
let browser;
try {
  browser = await chromium.launch({ channel:'chrome' });
  const page = await browser.newPage();
  await page.addInitScript(() => {
    if (window !== top) return;
    window.samples = [];
    document.addEventListener('click', e => { if (e.target.closest('.native-workspace-tab')) window.clickAt = performance.now(); }, true);
    addEventListener('message', e => {
      if (e.origin !== location.origin || e.source !== document.querySelector('iframe')?.contentWindow || !e.data.paint) return;
      window.samples.push({ path:e.data.paint, clickAt:window.clickAt, firstImageMs:performance.now()-window.clickAt });
    });
  });
  await page.goto('http://127.0.0.1:' + server.address().port);
  for (const [i, index] of [0,1,0].entries()) {
    const slot = slots[index], path = '/' + slot;
    const row = page.locator('.native-workspace-tab').filter({hasText:titles[index]});
    await row.click();
    await page.waitForFunction(n => window.samples.length >= n, i+1);
    const sample = await page.evaluate(path => {
      const entry = performance.getEntriesByType('resource').filter(e=>new URL(e.name).pathname === path).at(-1);
      const sample = window.samples.at(-1);
      return { ...sample, connectionStartMs:entry?.startTime-sample.clickAt };
    }, path);
    assert.equal(sample.path,path);
    assert.ok(sample.connectionStartMs >= 0 && sample.firstImageMs >= sample.connectionStartMs, JSON.stringify(sample));
    console.log(JSON.stringify({ slot, connectionStartMs:sample.connectionStartMs, firstImageMs:sample.firstImageMs }));
    if (i === 0) {
      // The toolbar requests fresh status and native inventory; leave both pending.
      await page.getByRole('button',{name:'Refresh browsers',exact:true}).first().click();
      await new Promise((done,fail)=>{const deadline=Date.now()+5000; const check=()=>pendingInventory.length>=2?done():Date.now()>deadline?fail(new Error('refresh did not reach both inventory reads')):setTimeout(check,20);check();});
    }
  }
  assert.ok(requests.every(r=>r.action==='view_focus' && r.params.operatorFocus===true));
  assert.deepEqual(requests.map(r=>r.params.targetId),['target-23','target-1']);
  for (const release of heldFocus.splice(0)) release(expiredFocus);
  const timeout = AbortSignal.timeout(5000);
  const latest = await Promise.race([currentFocus, new Promise((_,fail) => timeout.addEventListener('abort', () => fail(timeout.reason), {once:true}))]);
  assert.equal(latest.params.targetId, 'target-23');
  assert.equal(new URL(page.frames().find(f=>f.parentFrame())?.url()).pathname,'/23');
  heldFocus.shift()(expiredFocus);
  const renewalDeadline = AbortSignal.timeout(3000);
  const renewed = await Promise.race([renewal, new Promise((_, fail) => renewalDeadline.addEventListener('abort', () => fail(Error('current focus request was never renewed')), {once:true}))]);
  assert.deepEqual(renewed, latest, 'renew only the current exact selection');
  await page.getByText('The selected tab could not be focused.', {exact:true}).waitFor();
  assert.equal(requests.length, 4, 'a second expiry ends the single renewal');
  await page.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready');
  const before = requests.length;
  const selected = page.frames().find(f => f.parentFrame());
  // A previously healthy stream can stall again long after initial connection.
  await page.clock.install();
  await page.clock.fastForward(16000);
  await selected.evaluate(() => { document.querySelector('#connection-status').dataset.state = 'connecting'; });
  await page.getByText('Connecting…',{exact:true}).waitFor({timeout:3000});
  await page.clock.fastForward(16000);
  const reconnect = page.getByRole('button', {name:'Reconnect to desktop',exact:true});
  const failure = page.locator('[data-native-viewer-failure="viewer-stream"]');
  await failure.waitFor();
  await page.getByRole('button',{name:'Subsystem health: Unavailable',exact:true}).waitFor();
  assert.equal(await failure.getByRole('button').count(),1);
  holdViewer = true;
  const retry = page.waitForRequest(r => new URL(r.url()).pathname === '/23' && r.isNavigationRequest());
  await reconnect.click();
  await retry;
  await page.getByText('Connecting…',{exact:true}).waitFor();
  await new Promise((done, fail) => {
    const deadline = Date.now()+5000;
    const check = () => releaseViewer ? done() : Date.now()>deadline ? fail(Error('viewer retry did not arrive')) : setTimeout(check,10);
    check();
  });
  releaseViewer();
  holdViewer = false;
  await page.locator('[data-native-viewer-failure="viewer-page"]').waitFor();
  const painted = await page.evaluate(() => window.samples.length);
  await reconnect.click();
  await page.waitForFunction(n => window.samples.length>n && window.samples.at(-1)?.path==='/23',painted);
  assert.equal(requests.length,before,'reconnecting a known desktop does not issue a focus or handoff request');
  assert.deepEqual([...heldPaths].sort(), ['/api/service/status','/api/v1/desktops/browser-windows']);
  assert.equal(await reconnect.count(),0);
  await page.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready');
  assert.equal(await page.getByRole('button',{name:'Subsystem health: Unavailable',exact:true}).count(),0);
  const recovered = page.frames().find(frame => frame.parentFrame());
  await recovered.evaluate(() => { document.querySelector('#connection-status').dataset.state = 'disconnected'; });
  await reconnect.waitFor();
  console.log('Stream failure, pending reconnect, page failure and first image recovery passed with both inventory reads held.');
  arrivalTest = true;
  const cold = await browser.newPage();
  await cold.goto('http://127.0.0.1:' + server.address().port);
  const opening = cold.waitForRequest(r => r.postDataJSON()?.action === 'remote_view_open');
  await cold.locator('.native-workspace-tab').filter({hasText:titles[0]}).click();
  const handoff = (await opening).postDataJSON();
  assert.equal(handoff.params.operatorFocus, true, 'cold selection requests operator focus');
  assert.equal(handoff.params.existingDesktopSelection, true, 'cold selection addresses an existing desktop');
  releaseDiscovery();
  await cold.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready');
  const finished = cold.waitForResponse(r => r.request().postDataJSON()?.action === 'remote_view_open');
  heldFocus.pop()();
  await finished;
  await cold.waitForTimeout(250);
  assert.deepEqual(arrivalRequests,['remote_view_open'],'late inventory connects the viewer without focusing the same selection twice');
  await cold.close();
  const joined = await browser.newPage();
  await joined.goto('http://127.0.0.1:' + server.address().port);
  const prepared = joined.waitForRequest(r => r.postDataJSON()?.action === 'remote_view_open');
  await joined.locator('.native-workspace-tab').filter({hasText:titles[0]}).click();
  await prepared;
  heldFocus.pop()();
  await joined.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready');
  const mounted = joined.frames().find(frame => frame.parentFrame());
  let navigations = 0;
  joined.on('framenavigated', frame => { if (frame.parentFrame()) navigations++; });
  const discovered = joined.waitForResponse(r => new URL(r.url()).pathname === '/api/v1/desktops/browser-windows');
  releaseDiscovery();
  await discovered;
  await joined.waitForTimeout(350);
  assert.equal(mounted.isDetached(), false, 'discovery must preserve the connected handoff frame');
  assert.equal(navigations, 0, 'one desktop selection should connect only once');
  await joined.close();

  partialDiscovery = true;
  arrivalRequests.length = 0;
  const recovery = await browser.newPage();
  await recovery.goto('http://127.0.0.1:' + server.address().port);
  await recovery.locator('.native-workspace-tab').filter({hasText:titles[0]}).click();
  await recovery.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready', null, {timeout:2000});
  assert.deepEqual(arrivalRequests,['remote_view_open','view_focus'],'recover the selected tab when discovery succeeds after handoff failure');
  await recovery.close();

  discoveryReads = 0;
  rejectHandoff = false;
  arrivalRequests.length = 0;
  const pending = await browser.newPage();
  const partial = pending.waitForResponse(r => new URL(r.url()).pathname === '/api/v1/desktops/browser-windows');
  await pending.goto('http://127.0.0.1:' + server.address().port);
  await partial;
  await pending.locator('.native-workspace-tab').filter({hasText:titles[0]}).click();
  // Selecting a tab can recover an incomplete observation while its handoff is pending.
  await pending.waitForFunction(() => document.querySelector('iframe')?.dataset.nativeViewerState === 'ready', null, {timeout:1500});
  assert.deepEqual(arrivalRequests, ['remote_view_open']);
  heldFocus.pop()();
  await pending.close();

} finally {
  for (const release of [...heldFocus,...pendingInventory]) release();
  await browser?.close();
  server.closeAllConnections();
  await new Promise(done=>server.close(done));
}
