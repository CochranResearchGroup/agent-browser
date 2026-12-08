import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, readFileSync, realpathSync } from 'node:fs';
import { loadavg } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';
import { inputTimingQualified, watchOperatorPixel, watchPixel } from './lib/viewer-input-presentation.js';
import { observePresentationInterior, paintAt, stableObservation, stableUpperMs } from './smoke-bound-viewer-outage.js';

const now = () => process.hrtime.bigint();
const elapsed = (a, b) => Number(b - a) / 1e6;

function managedChrome(owned, chrome) {
  return owned.find(({ pid }) => {
    try {
      const args = readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0');
      return realpathSync(`/proc/${pid}/exe`) === realpathSync(chrome)
        && args.some((arg) => arg.startsWith('--user-data-dir='))
        && !args.some((arg) => arg.startsWith('--type='));
    } catch {
      return false;
    }
  });
}

function nativeDisplayEnv(pid, env) {
  const result = { ...env };
  delete result.DISPLAY;
  delete result.XAUTHORITY;
  for (const field of readFileSync(`/proc/${pid}/environ`, 'utf8').split('\0')) {
    const separator = field.indexOf('=');
    const key = field.slice(0, separator);
    if (key === 'DISPLAY' || key === 'XAUTHORITY') result[key] = field.slice(separator + 1);
  }
  assert(result.DISPLAY, 'The fixture receiver must have a native display');
  return result;
}

// Bound the receiver window on both arms by its own PID and distinct synthetic title.
async function findWindow(x, pid, title) {
  for (let i = 0; i < 100; i++) {
    try {
      const matches = x('search', '--all', '--onlyvisible', '--pid', String(pid), '--name',
        '^' + title + '( - (Google Chrome|Chromium))?$').split('\n');
      if (matches.length === 1 && x('getwindowpid', matches[0]) === String(pid)) return matches[0];
    } catch {
      // The mapped window and its _NET_WM_PID property may arrive independently.
    }
    await sleep(40);
  }
  throw Error(`Expected one visible receiver window with the exact title and fixture PID ${pid}`);
}

// The canvas precedes the screenshot of the composited viewer. Both observations
// are upper bounds because the browser schedules the callbacks independently.
async function canvasColor(page, rgb) {
  const handle = await page.waitForFunction(
    (expected) => Array.from(document.querySelectorAll('#desktop-surface canvas')).some((canvas) => {
      if (!canvas.width || !canvas.height) return false;
      const ctx = canvas.getContext('2d');
      if (!ctx) return false;
      const pixel = ctx.getImageData(canvas.width >> 1, canvas.height >> 1, 1, 1).data;
      return pixel[3] && expected.every((v, i) => Math.abs(pixel[i] - v) < 8);
    }),
    rgb, { polling: 'raf', timeout: 5000 },
  );
  const observed = now();
  await handle.dispose();
  return observed;
}

async function measureGesture({ page, event, rgb, events, source, clickPoint, targetPixel, operatorPixel }) {
  const offset = events.length;
  await Promise.all([targetPixel.arm(rgb), operatorPixel.arm(rgb)]);
  const samples = [];
  const before = await stableObservation();
  const start = now();
  const canvas = canvasColor(page, rgb);
  const dispatch = event === 'click' ? page.mouse.click(...clickPoint) : page.keyboard.press('a');
  const interior = observePresentationInterior();
  let results;
  let bounds;
  try {
    results = await Promise.all([
      canvas,
      (async () => {
        const composited = await paintAt(page, rgb, 5000, { samples });
        return { composited, after: await stableObservation() };
      })(),
      dispatch.then(() => { const ack = now(); interior.start(); return ack; }),
      targetPixel.read(),
      operatorPixel.read().then((display) => {
        bounds = interior.finish(display.lastDifferent);
        return display;
      }),
    ]);
  } finally {
    interior.finish();
  }
  const [canvasAt, screenshot, dispatched, x11At, display] = results;
  assert(x11At.at >= start && display.at >= start, 'A witness matched before the input');
  const receiver = events[offset];
  assert.equal(receiver?.source, source, 'Wrong native window received input');
  assert.equal(receiver.type, event);
  return {
    source, event,
    transport: process.env.AGENT_BROWSER_SMOKE_FORCE_HTTP === '1' ? 'http' : 'websocket',
    mode: process.env.AGENT_BROWSER_SMOKE_CDP_FREE === '1' ? 'cdp_free' : 'cdp',
    dispatchAckMs: elapsed(start, dispatched),
    receiverMs: elapsed(start, receiver.received),
    nativePixelMs: elapsed(start, x11At.at),
    viewerCanvasMs: elapsed(start, canvasAt),
    operatorPixelMs: elapsed(start, display.at),
    operatorPixelStableUpperMs: stableUpperMs(before, display.stable),
    ...(bounds.lower !== undefined && { operatorPixelStableLowerMs: bounds.lower }),
    ...(bounds.failed && { operatorPixelLowerUnavailable: true }),
    pixelToStableReplyMs: elapsed(display.at, display.qualifiedAt),
    startUtcWindowMs: Number(BigInt(before.latestUtcNs) - BigInt(before.earliestUtcNs)) / 1e6,
    endUtcWindowMs: Number(BigInt(display.stable.latestUtcNs) - BigInt(display.stable.earliestUtcNs)) / 1e6,
    compositedMs: elapsed(start, screenshot.composited),
    stableUpperMs: stableUpperMs(before, screenshot.after),
    loadAverage: loadavg(),
    cpuAllowedList: /^Cpus_allowed_list:\s*(.+)$/m.exec(readFileSync('/proc/self/status', 'utf8'))?.[1],
    samples: samples.map((s) => ({
      requestMs: elapsed(start, s.requested),
      completedMs: elapsed(start, s.captured),
      decodedMs: elapsed(start, s.decoded),
    })),
  };
}

export async function measureMatchedViewerInput({ page, chrome, env, root, events, owned }) {
  const target = managedChrome(owned, chrome);
  assert(target, 'Expected fixture-owned Chrome receiver');
  const displayEnv = nativeDisplayEnv(target.pid, env);
  const x = (...args) => execFileSync('xdotool', args, {
    env: displayEnv, encoding: 'utf8', timeout: 3000, stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
  const managedWindow = await findWindow(x, target.pid, 'Handoff input receiver');
  const geometry = Object.fromEntries(
    x('getwindowgeometry', '--shell', managedWindow).split('\n').map((line) => line.split('=')),
  );
  const direct = spawn(chrome, [
    '--user-data-dir=' + env.AGENT_BROWSER_HOME + '/matched-direct-' + process.pid,
    '--no-sandbox', '--no-first-run', '--no-default-browser-check', '--disable-dev-shm-usage',
    '--disable-background-networking', '--disable-sync',
    '--window-size=' + geometry.WIDTH + ',' + geometry.HEIGHT,
    '--window-position=' + geometry.X + ',' + geometry.Y,
    'http://127.0.0.1:55448/?direct=1',
  ], { env: displayEnv, stdio: 'ignore' });
  const closed = once(direct, 'exit');
  const targetPixel = watchPixel(displayEnv,
    Number(geometry.X) + Math.floor(Number(geometry.WIDTH) / 2),
    Number(geometry.Y) + Math.floor(Number(geometry.HEIGHT) / 2));
  let operatorPixel;
  try {
    const directWindow = await findWindow(x, direct.pid, 'Handoff input receiver direct');
    const box = await page.locator('#desktop-surface canvas').first().boundingBox();
    assert(box);
    const clickPoint = [box.x + box.width / 2, box.y + box.height / 2];
    assert.notEqual(env.DISPLAY, displayEnv.DISPLAY, 'Receiver and operator must have independent displays');
    operatorPixel = await watchOperatorPixel(page, clickPoint);
    const rows = [];
    // The mirrored order puts each window on both sides of the comparison.
    for (const source of ['managed', 'direct', 'direct', 'managed']) {
      const windowId = source === 'managed' ? managedWindow : directWindow;
      assert.equal(x('getwindowpid', windowId), String(source === 'managed' ? target.pid : direct.pid));
      x('windowraise', windowId);
      x('windowfocus', '--sync', windowId);
      assert.equal(x('getwindowfocus'), windowId);
      await page.mouse.move(clickPoint[0] - 100, clickPoint[1]);
      await page.mouse.move(...clickPoint, { steps: 100 });
      for (const [event, rgb] of [['click', [25, 135, 70]], ['key', [120, 55, 174]]]) {
        const row = await measureGesture({
          page, event, rgb, events, source, clickPoint, targetPixel, operatorPixel,
        });
        appendFileSync(root + '/matched-input.jsonl', JSON.stringify(row) + '\n', { mode: 0o600 });
        rows.push(row);
      }
    }
    const operatorPixelQualified = rows.every((row) => inputTimingQualified({
      receiverMs: row.receiverMs, presentedMs: row.operatorPixelMs, presentedUpperMs: row.operatorPixelStableUpperMs,
    }));
    const screenshotQualified = rows.every((row) => row.stableUpperMs <= 1000 && row.compositedMs <= 1000);
    return { rows, operatorPixelQualified, screenshotQualified, accepted: operatorPixelQualified };
  } finally {
    direct.kill('SIGTERM');
    await Promise.all([targetPixel.close(), operatorPixel?.close(), closed]);
  }
}
