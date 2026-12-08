import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

// Keep the one-second objective on the displayed receiver result. The screenshot
// remains a conservative fallback for callers without a separate operator display.
export function inputTimingQualified(timing) {
  const displayObserved = 'presentedMs' in timing || 'presentedUpperMs' in timing;
  const measurements = displayObserved
    ? [timing.receiverMs, timing.presentedMs, timing.presentedUpperMs]
    : [timing.receiverMs, timing.paintMs, timing.stableUpperMs];
  return measurements.every((ms) => Number.isFinite(ms) && ms >= 0 && ms <= 1000);
}

export function watchPixel(env, x, y, { qualify = false, timeoutMs = 5000 } = {}) {
  const child = spawn('/usr/bin/python3', [
    fileURLToPath(new URL('../viewer-x11-pixel-observer.py', import.meta.url)),
    String(x), String(y), String(timeoutMs), ...(qualify ? ['--stable-after'] : []),
  ], { env, stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const exited = once(child, 'exit');
  async function next(phase) {
    let timer;
    try {
      const timeout = new Promise((_, reject) => {
        // Bound an unresponsive X server as well as the independent StableTime
        // read that follows a matched pixel. Only this witness process is owned.
        timer = setTimeout(() => {
          child.kill('SIGKILL');
          reject(Error('X11 pixel observer stopped responding during ' + phase));
        }, timeoutMs + 5000);
      });
      const { value, done } = await Promise.race([lines.next(), timeout]);
      assert(!done, 'X11 pixel observer exited during ' + phase);
      const reply = JSON.parse(value);
      if (reply.error) throw Error(reply.error);
      assert.equal(reply.phase, phase);
      return reply;
    } finally {
      clearTimeout(timer);
    }
  }
  return {
    async arm(rgb) {
      child.stdin.write(rgb.join(' ') + '\n');
      await next('armed');
    },
    async read() {
      const { atNs, lastDifferentAtNs, qualifiedAtNs, stable } = await next('matched');
      // Both processes use the same Linux CLOCK_MONOTONIC in this fixture.
      const at = BigInt(atNs);
      assert(at <= process.hrtime.bigint(), 'X11 event was observed in a different clock domain');
      return { at, lastDifferent: BigInt(lastDifferentAtNs), qualifiedAt: BigInt(qualifiedAtNs), stable };
    },
    async close() {
      child.stdin.end();
      if (child.exitCode === null) child.kill('SIGTERM');
      await exited;
    },
  };
}

export async function watchOperatorPixel(page, point, timeoutMs = 5000) {
  const position = await page.evaluate(([x, y]) => ({
    x: Math.round(window.screenX + (window.outerWidth - window.innerWidth) / 2 + x),
    y: Math.round(window.screenY + window.outerHeight - window.innerHeight + y),
  }), point);
  // Keep the configured StableTime client in the operator environment. The
  // synthetic target browser has an intentionally empty temporary home.
  return watchPixel(process.env, position.x, position.y, { qualify: true, timeoutMs });
}
