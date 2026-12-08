import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
const require = createRequire(import.meta.url);
const { PNG } = createRequire(require.resolve('playwright'))('playwright-core/lib/utilsBundle');
const millis = (begin, end) => Number(end - begin) / 1e6;

async function stableObservation() {
  const helper = process.env.AGENT_BROWSER_SMOKE_TIME_OBSERVER;
  assert(helper, 'Pin the Remote View administrator_time_observation.py helper');
  const { stdout } = await promisify(execFile)('/usr/bin/python3', [helper], { timeout: 5000 });
  return JSON.parse(stdout);
}

// Compare the supported StableTime service's already-qualified observations.
// One tick of outward rounding covers the counter sampling boundary.
function stableUpperMs(start, end) {
  for (const field of ['epoch', 'frequencyHz', 'ratePpm', 'maximumAgeNs']) {
    assert.equal(start[field], end[field]);
  }
  const ticks = BigInt(end.counter) - BigInt(start.counter);
  assert(ticks >= 0n);
  const denominator = BigInt(end.frequencyHz) * (1_000_000n - BigInt(end.ratePpm));
  const upper = ((ticks + 1n) * 1_000_000_000_000_000n + denominator - 1n) / denominator;
  assert(BigInt(start.acquisitionAgeNs) + upper <= BigInt(end.maximumAgeNs));
  const utcUpper = BigInt(end.latestUtcNs) - BigInt(start.earliestUtcNs);
  assert(utcUpper >= 0n && upper >= BigInt(end.earliestUtcNs) - BigInt(start.latestUtcNs));
  return Number(utcUpper < upper ? utcUpper : upper) / 1e6;
}

async function paintAt(page, rgb, timeoutMs = 3000) {
  const started = process.hrtime.bigint();
  while (millis(started, process.hrtime.bigint()) < timeoutMs) {
    const image = await page.screenshot({ timeout: 3000 });
    const captured = process.hrtime.bigint();
    const { data } = PNG.sync.read(image);
    let matching = 0;
    for (let i = 0; i < data.length; i += 32) {
      if (
        Math.abs(data[i] - rgb[0]) < 8 && Math.abs(data[i + 1] - rgb[1]) < 8 &&
        Math.abs(data[i + 2] - rgb[2]) < 8 && ++matching >= 100
      ) {
        return captured;
      }
    }
  }
  await page.screenshot({
    path: process.env.AGENT_BROWSER_SMOKE_NATIVE_FIXTURE_HOME +
      '/synthetic-outage-paint-failure.png',
  });
  throw Error('Native viewer did not paint receiver color ' + rgb.join(','));
}

// Measure from activating the operator link through the first identifiable desktop pixels.
export async function measureHandoffLinkPaint(page, handoffUrl) {
  await page.setContent('<a id="handoff">Open desktop</a>');
  const link = page.locator('#handoff');
  await link.evaluate((anchor, url) => { anchor.href = url; }, handoffUrl);
  const before = await stableObservation();
  const started = process.hrtime.bigint();
  const stages = {};
  const elapsed = () => millis(started, process.hrtime.bigint());
  const documentResponse = (response) => {
    if (response.request().resourceType() !== 'document') return;
    if (response.status() >= 300 && response.status() < 400) stages.redirectResponseMs ??= elapsed();
    if (response.ok()) stages.documentResponseMs ??= elapsed();
  };
  const domReady = () => { stages.domContentLoadedMs ??= elapsed(); };
  const socket = () => { stages.firstWebSocketMs ??= elapsed(); };
  page.on('response', documentResponse);
  page.on('domcontentloaded', domReady);
  page.on('websocket', socket);
  try {
    const [, {painted, after}] = await Promise.all([
      link.click(),
      (async () => {
        const painted = await paintAt(page, [44, 97, 76], 30000);
        return { painted, after: await stableObservation() };
      })(),
    ]);
    return { ...stages, elapsedMs: millis(started, painted), stableUpperMs: stableUpperMs(before, after) };
  } finally {
    page.off('response', documentResponse);
    page.off('domcontentloaded', domReady);
    page.off('websocket', socket);
  }
}

export function createBoundViewerOutageProbe() {
  const events = [];
  const pageLoads = [];
  // Count trusted events at the synthetic application, independently of the viewer and Agent Browser.
  const receiver = createServer((request, response) => {
    if (request.method === 'POST' && ['/click', '/key'].includes(request.url)) {
      events.push({ type: request.url.slice(1), received: process.hrtime.bigint() });
      response.writeHead(204).end();
      return;
    }
    if (request.url === '/') pageLoads.push('receiver');
    response.setHeader('content-type', 'text/html');
    response.end(
      `<title>Handoff input receiver</title><body style="background:#2c614c;height:100vh;margin:0" tabindex="0">
      <script>for (const [event, path, color] of [['click','click','#198746'],['keydown','key','#7837ae']]) {
        document.addEventListener(event, e => { if (!e.isTrusted) return;
          document.body.style.background = color; fetch('/'+path,{method:'POST'});
        });
      }</script></body>`,
    );
  });
  return { receiver, events, pageLoads };
}

export async function exerciseBoundViewerOutage({ page, viewing, cut, events }) {
  const connected = (viewer) =>
    viewer.locator('#connection-status[data-state=connected]').waitFor();
  const eye = (viewer) => viewer.locator('#view-only');
  const peer = await viewing.newPage();
  for (const target of [peer, page]) target.setDefaultTimeout(15000);
  const navigation = { waitUntil: 'domcontentloaded', timeout: 15000 };
  await peer.goto(page.url(), navigation);
  await connected(peer);
  if ((await eye(peer).getAttribute('aria-pressed')) === 'false') await eye(peer).click();
  assert.equal(await eye(peer).getAttribute('aria-pressed'), 'true');
  assert.equal(await eye(page).getAttribute('aria-pressed'), 'false');
  const nativeUrl = new URL(page.url());
  let activeFrame = page.mainFrame();
  assert.deepEqual(events, [], 'Receiver must be untouched at the outage boundary');
  const { attempts, restore } = await cut();
  let inputInProgress = false;
  const controlRequests = [];
  const watchControl = (request) => {
    const path = new URL(request.url()).pathname;
    if (
      inputInProgress &&
      (path.startsWith('/api/native-control/') || path.startsWith('/handoff/agent-browser/'))
    ) {
      controlRequests.push(
        path.startsWith('/api/native-control/') ? 'native control' : 'handoff resolution',
      );
    }
  };
  viewing.on('request', watchControl);
  try {
    const measurements = [];
    async function input(viewer, frame, key, measure) {
      await viewer.bringToFront();
      const surface = frame.locator('#desktop-surface canvas').first();
      const box = await surface.boundingBox();
      assert(box);
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      await viewer.mouse.move(x - 100, y);
      await viewer.mouse.move(x, y, { steps: 100 });
      const offset = events.length;
      if (measure && offset === 0) await paintAt(viewer, [44, 97, 76]);
      const beforeClick = measure && await stableObservation();
      const clickStart = process.hrtime.bigint();
      await viewer.mouse.click(x, y);
      const clickPaint = measure && await paintAt(viewer, [25, 135, 70]);
      const afterClick = measure && await stableObservation();
      const keyStart = process.hrtime.bigint();
      await viewer.keyboard.press(key);
      if (measure) {
        const keyPaint = await paintAt(viewer, [120, 55, 174]);
        const afterKey = await stableObservation();
        const [click, keyEvent] = events.slice(offset);
        assert.equal(click?.type, 'click');
        assert.equal(keyEvent?.type, 'key');
        const timing = {
          clickStableUpperMs: stableUpperMs(beforeClick, afterClick),
          keyStableUpperMs: stableUpperMs(afterClick, afterKey),
          clickReceiverMs: millis(clickStart, click.received),
          clickPaintMs: millis(clickStart, clickPaint),
          keyReceiverMs: millis(keyStart, keyEvent.received),
          keyPaintMs: millis(keyStart, keyPaint),
        };
        measurements.push(timing);
        assert(Object.values(timing).every((ms) => ms >= 0 && ms <= 1000), JSON.stringify(timing));
      }
    }
    for (const phase of ['first input', 'after reconnect', 'root viewer']) {
      if (phase === 'after reconnect') {
        await page.reload(navigation);
        await connected(page);
        await peer.reload(navigation);
        await connected(peer);
      }
      if (phase === 'root viewer') {
        await page.goto(nativeUrl.origin + '/?include_hidden=true', navigation);
        const desktopId = await page.locator('.desktop-card').evaluateAll(
          (cards, pathname) =>
            cards.find((card) => {
              const link = card.querySelector('.open-action');
              return link && new URL(link.href).pathname === pathname;
            })?.dataset.desktopId,
          nativeUrl.pathname,
        );
        assert(desktopId, 'Root has no card for the bound native desktop');
        await page.locator('button.desktop-select').evaluateAll(
          (buttons, id) => buttons.find((b) => b.dataset.desktopId === id).click(),
          desktopId,
        );
        await page.waitForFunction(
          (slot) =>
            document.querySelector('#viewer-frame')?.contentDocument?.querySelector('#viewer')
              ?.dataset.slot === slot,
          nativeUrl.pathname.slice(1),
        );
        activeFrame = await (await page.locator('#viewer-frame').elementHandle()).contentFrame();
        await connected(activeFrame);
      }
      assert.equal(await eye(peer).getAttribute('aria-pressed'), 'true');
      assert.equal(await eye(activeFrame).getAttribute('aria-pressed'), 'false');
      console.log('Bound viewer outage:', phase);
      inputInProgress = true;
      await input(peer, peer, 'v', false);
      await input(page, activeFrame, 'a', true);
      inputInProgress = false;
      const length = measurements.length * 2;
      const expected = measurements.flatMap(() => ['click', 'key']);
      for (let i = 0; i < 100 && events.length < length; i++) {
        await new Promise((r) => setTimeout(r, 25));
      }
      assert.deepEqual(events.map((event) => event.type), expected, phase);
    }
    // The browser mode badge refreshes independently. A bound native viewer may
    // query it even while the owner is down. Any resume, bind, ownership or
    // unknown callback after the outage starts violates this acceptance.
    assert.deepEqual(
      attempts.filter((request) => request.operation !== 'mode'),
      [],
      'bound viewers requested ownership or re-resolution during outage',
    );
    assert.deepEqual(
      controlRequests,
      [],
      'Ordinary native input requested control or handoff resolution',
    );
    return {
      controlRequests,
      measurements,
      receiverEvents: events.map((event) => event.type),
      ownerRequests: [...attempts],
      peerStayedViewOnly: true,
      reconnectedDuringOutage: true,
      rootViewer: true,
    };
  } finally {
    viewing.off('request', watchControl);
    try {
      restore();
    } finally {
      await peer.close();
    }
  }
}
