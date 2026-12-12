import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { inputTimingQualified, watchOperatorPixel } from './lib/viewer-input-presentation.js';
const require = createRequire(import.meta.url);
const { PNG } = createRequire(require.resolve('playwright'))('playwright-core/lib/utilsBundle');
const millis = (begin, end) => Number(end - begin) / 1e6;

export async function stableObservation() {
  const helper = process.env.AGENT_BROWSER_SMOKE_TIME_OBSERVER;
  assert(helper, 'Pin the Remote View administrator_time_observation.py helper');
  const { stdout } = await promisify(execFile)('/usr/bin/python3', [helper], { timeout: 5000 });
  return JSON.parse(stdout);
}

// Compare the supported StableTime service's already-qualified observations.
// One tick of outward rounding covers the counter sampling boundary.
export function stableUpperMs(start, end) {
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

export async function paintAt(page, rgb, timeoutMs = 3000, { samples, onNavigationCaptureRetry } = {}) {
  const started = process.hrtime.bigint();
  while (millis(started, process.hrtime.bigint()) < timeoutMs) {
    const requested = process.hrtime.bigint();
    // A cold navigation has its own deadline. A heavily scheduled capture
    // must not inherit the shorter timeout used by established input checks.
    const remainingMs = Math.max(1, Math.ceil(timeoutMs - millis(started, requested)));
    let image;
    try {
      image = await page.screenshot({ timeout: remainingMs });
    } catch (error) {
      // Switching renderer surfaces during the authenticated redirect can
      // invalidate a capture. Continue observing the same navigation.
      if (!onNavigationCaptureRetry || page.isClosed() ||
          !/Unable to capture screenshot|Execution context was destroyed/.test(error.message)) throw error;
      onNavigationCaptureRetry();
      await new Promise((resolve) => setTimeout(resolve, 25));
      continue;
    }
    const captured = process.hrtime.bigint();
    const { data } = PNG.sync.read(image);
    samples?.push({ requested, captured, decoded: process.hrtime.bigint() });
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

export function stableLowerInsidePresentation(observations, lastDifferent) {
  const within = observations.filter((item) => item.at < lastDifferent);
  if (within.length < 2) return undefined;
  const first = within[0].stable;
  const last = within.at(-1).stable;
  stableUpperMs(first, last);
  const lower = BigInt(last.earliestUtcNs) - BigInt(first.latestUtcNs);
  return Number(lower > 0n ? lower : 0n) / 1e6;
}

// Start only after dispatch. A qualified lower bound uses service readings
// completed before an X11 request that still found the old operator pixel.
export function observePresentationInterior() {
  let running = false;
  let stopped = false;
  let failed = false;
  let timer;
  const observations = [];
  async function poll() {
    try {
      const stable = await stableObservation();
      if (stopped) return;
      observations.push({ at: process.hrtime.bigint(), stable });
      timer = setTimeout(poll, 350);
    } catch {
      failed = true;
    }
  }
  return {
    start() {
      if (running || stopped) return;
      running = true;
      void poll();
    },
    finish(lastDifferent) {
      stopped = true;
      clearTimeout(timer);
      const lower = lastDifferent && stableLowerInsidePresentation(observations, lastDifferent);
      return { lower, failed };
    },
  };
}

// Measure from activating the operator link through the first identifiable desktop pixels.
export async function measureHandoffLinkPaint(page, handoffUrl) {
  await page.setContent('<a id="handoff">Open desktop</a>');
  const link = page.locator('#handoff');
  await link.evaluate((anchor, url) => { anchor.href = url; }, handoffUrl);
  await page.bringToFront();
  const viewport = page.viewportSize();
  const witness = process.env.AGENT_BROWSER_SMOKE_OPERATOR_DISPLAY === '1'
    ? await watchOperatorPixel(page, [viewport.width / 2, viewport.height / 2], 30000)
    : null;
  let started;
  const interior = observePresentationInterior();
  const stages = {};
  const requestStarted = (request) => {
    if (witness && request.isNavigationRequest() && request.frame() === page.mainFrame()) interior.start();
  };
  const elapsed = () => millis(started, process.hrtime.bigint());
  const documentResponse = (response) => {
    const path = new URL(response.url()).pathname;
    if (path.startsWith('/guacamole/tunnel') && response.ok()) stages.firstHttpTunnelResponseMs ??= elapsed();
    if (response.request().resourceType() !== 'document') return;
    if (response.status() >= 300 && response.status() < 400) stages.redirectResponseMs ??= elapsed();
    if (response.ok()) stages.documentResponseMs ??= elapsed();
  };
  const domReady = () => { stages.domContentLoadedMs ??= elapsed(); };
  const socket = (connection) => {
    stages.firstWebSocketMs ??= elapsed();
    if (new URL(connection.url()).pathname.includes('guacamole')) {
      stages.firstTunnelSocketMs ??= elapsed();
      connection.once('framereceived', () => { stages.firstTunnelMessageMs ??= elapsed(); });
    }
  };
  try {
    if (witness) await witness.arm([44, 97, 76]);
    const before = await stableObservation();
    started = process.hrtime.bigint();
    page.on('request', requestStarted);
    page.on('response', documentResponse);
    page.on('domcontentloaded', domReady);
    page.on('websocket', socket);
    const [, {painted, after}, displayed] = await Promise.all([
      link.click(),
      (async () => {
        const painted = await paintAt(page, [44, 97, 76], 30000, {
          onNavigationCaptureRetry: () => {
            stages.navigationCaptureRetries = (stages.navigationCaptureRetries ?? 0) + 1;
          },
        });
        return { painted, after: await stableObservation() };
      })(),
      witness?.read(),
    ]);
    const { lower, failed } = interior.finish(displayed?.lastDifferent);
    if (lower !== undefined) stages.presentationLowerMs = lower;
    if (failed) stages.presentationLowerUnavailable = true;
    return {
      ...stages, elapsedMs: millis(started, painted), stableUpperMs: stableUpperMs(before, after),
      ...(displayed && {
        presentedMs: millis(started, displayed.at),
        presentationUpperMs: stableUpperMs(before, displayed.stable),
      }),
    };
  } finally {
    interior.finish();
    page.off('request', requestStarted);
    page.off('response', documentResponse);
    page.off('domcontentloaded', domReady);
    page.off('websocket', socket);
    await witness?.close();
  }
}

export function createBoundViewerOutageProbe() {
  const events = [];
  const pageLoads = [];
  // Count trusted events at the synthetic application, independently of the viewer and Agent Browser.
  const receiver = createServer((request, response) => {
    const url = new URL(request.url, 'http://localhost');
    if (request.method === 'POST' && ['/click', '/key'].includes(url.pathname)) {
      events.push({ type: url.pathname.slice(1), source: url.searchParams.get('source') || 'managed', brave: request.headers['x-fixture-brave'] === 'true', received: process.hrtime.bigint() });
      response.writeHead(204).end();
      return;
    }
    if (request.url === '/') pageLoads.push('receiver');
    response.setHeader('content-type', 'text/html');
    response.end(
      `<title>Handoff input receiver${url.searchParams.get('direct') === '1' ? ' direct' : ''}</title><body style="background:#2c614c;height:100vh;margin:0" tabindex="0">
      <script>for (const [event, path, color] of [['click','click','#198746'],['keydown','key','#7837ae']]) {
        document.addEventListener(event, e => { if (!e.isTrusted) return;
          document.body.style.background = color; fetch('/'+path+(location.search==='?direct=1'?'?source=direct':''),{method:'POST',headers:{'X-Fixture-Brave':String(!!navigator.brave)}});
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
      if (!measure) {
        await viewer.mouse.click(x, y);
        await viewer.keyboard.press(key);
        return;
      }
      const witness = process.env.AGENT_BROWSER_SMOKE_OPERATOR_DISPLAY === '1'
        ? await watchOperatorPixel(viewer, [x, y])
        : null;
      async function gesture(name, color, send) {
        if (witness) await witness.arm(color);
        const before = await stableObservation();
        const started = process.hrtime.bigint();
        const [{ painted, after }, presentation] = await Promise.all([
          (async () => {
            await send();
            const painted = await paintAt(viewer, color);
            return { painted, after: await stableObservation() };
          })(),
          witness?.read(),
        ]);
        const receiver = events[name === 'click' ? offset : offset + 1];
        assert.equal(receiver?.type, name);
        const timing = {
          receiverMs: millis(started, receiver.received),
          paintMs: millis(started, painted),
          stableUpperMs: stableUpperMs(before, after),
        };
        if (presentation) {
          timing.presentedMs = millis(started, presentation.at);
          timing.presentedUpperMs = stableUpperMs(before, presentation.stable);
        }
        return timing;
      }
      try {
        const click = await gesture('click', [25, 135, 70], () => viewer.mouse.click(x, y));
        const keyEvent = await gesture('key', [120, 55, 174], () => viewer.keyboard.press(key));
        const timing = {
          clickStableUpperMs: click.stableUpperMs,
          keyStableUpperMs: keyEvent.stableUpperMs,
          clickReceiverMs: click.receiverMs,
          clickPaintMs: click.paintMs,
          keyReceiverMs: keyEvent.receiverMs,
          keyPaintMs: keyEvent.paintMs,
        };
        if (witness) Object.assign(timing, {
          clickPresentedMs: click.presentedMs, clickPresentationUpperMs: click.presentedUpperMs,
          keyPresentedMs: keyEvent.presentedMs, keyPresentationUpperMs: keyEvent.presentedUpperMs,
        });
        measurements.push(timing);
        console.log('Bound input measurements:', JSON.stringify(timing));
        assert(inputTimingQualified(click) && inputTimingQualified(keyEvent), JSON.stringify(timing));
      } finally {
        await witness?.close();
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
