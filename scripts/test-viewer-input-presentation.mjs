import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import test, { before, after } from 'node:test';
import { paintAt, stableLowerInsidePresentation } from './smoke-bound-viewer-outage.js';
import { inputTimingQualified, watchPixel } from './lib/viewer-input-presentation.js';

// Keep one authenticated X server open for this test process. Both the direct
// and node --test entry points register the same cases with their own runner.
let privateDisplay;
let displayExited;
let displayEnv;
before(async () => {
  privateDisplay = spawn('xvfb-run', [
    '-a', '-n', '310', '-s', '-screen 0 320x200x24 -nolisten tcp -noreset',
    process.execPath, '-e',
    'console.log(JSON.stringify([process.env.DISPLAY,process.env.XAUTHORITY])); process.stdin.resume()',
  ], { stdio: ['pipe', 'pipe', 'inherit'] });
  displayExited = once(privateDisplay, 'exit');
  const lines = createInterface({ input: privateDisplay.stdout });
  const [line] = await Promise.race([
    once(lines, 'line'),
    displayExited.then(() => { throw Error('Private test display exited before readiness'); }),
  ]);
  const [display, authority] = JSON.parse(line);
  assert(display && authority);
  displayEnv = { ...process.env, DISPLAY: display, XAUTHORITY: authority };
}, { timeout: 10000 });
after(async () => {
  privateDisplay?.stdin.end();
  await displayExited;
});

test('visible input qualifies on the independently bounded display pixel', () => {
  const base = { receiverMs: 106, paintMs: 808, stableUpperMs: 1145 };
  assert.equal(inputTimingQualified(base), false);
  assert.equal(inputTimingQualified({ ...base, presentedMs: 343, presentedUpperMs: 454 }), true);
  assert.equal(inputTimingQualified({ ...base, paintMs: 450, stableUpperMs: 650,
    presentedMs: 890, presentedUpperMs: 1040 }), false);
  assert.equal(inputTimingQualified({ ...base, presentedMs: -1, presentedUpperMs: 450 }), false);
  assert.equal(inputTimingQualified({ ...base, stableUpperMs: 500, presentedUpperMs: 450 }), false);
});

test('a changed pixel must match the requested color on the fixture display', async () => {
  const color = (value) => execFileSync('xsetroot', ['-solid', value], { env: displayEnv });
  const target = [25, 135, 70];
  color('#102030');
  const witness = watchPixel(displayEnv, 20, 20, { timeoutMs: 700 });
  try {
    await witness.arm(target);
    color('#198746');
    const match = await witness.read();
    assert(match.at > 0n);
    color('#102030');
    await witness.arm(target);
    color('#123456');
    await assert.rejects(witness.read(), /expected color.*last pixel.*18, 52, 86/i);
  } finally {
    await witness.close();
  }
});

test('a stale matching color cannot arm an input measurement', async () => {
  execFileSync('xsetroot', ['-solid', '#198746'], { env: displayEnv });
  const witness = watchPixel(displayEnv, 20, 20, { timeoutMs: 500 });
  try {
    await assert.rejects(witness.arm([25, 135, 70]), /before input/);
  } finally {
    await witness.close();
  }
});

test('an input that never paints fails within the observer deadline', async () => {
  execFileSync('xsetroot', ['-solid', '#102030'], { env: displayEnv });
  const witness = watchPixel(displayEnv, 20, 20, { timeoutMs: 500 });
  try {
    await witness.arm([25, 135, 70]);
    await assert.rejects(witness.read(), /expected color.*after input.*last pixel.*16, 32, 48/i);
  } finally {
    await witness.close();
  }
});


test('a transient redirect capture retries observation without replaying a click', async () => {
  const require = createRequire(import.meta.url);
  const { PNG } = createRequire(require.resolve('playwright'))('playwright-core/lib/utilsBundle');
  const png = new PNG({ width: 80, height: 80 });
  png.data.fill(255);
  const image = PNG.sync.write(png);
  let attempts = 0;
  const page = {
    isClosed: () => false,
    async screenshot() {
      if (++attempts === 1) throw Error('Unable to capture screenshot');
      return image;
    },
  };
  let retries = 0;
  await paintAt(page, [255, 255, 255], 2000, { onNavigationCaptureRetry: () => retries++ });
  assert.equal(retries, 1);
  assert.equal(attempts, 2);
  attempts = 0;
  await assert.rejects(paintAt(page, [255, 255, 255]), /Unable to capture screenshot/);
  assert.equal(attempts, 1);
});

test('a lower bound excludes readings completed after the last unpainted pixel', () => {
  const reading = (at, milliseconds) => ({
    at: BigInt(at), stable: {
      epoch: 'fixture', frequencyHz: '1000000000', ratePpm: 0, maximumAgeNs: '10000000000',
      counter: String(milliseconds * 1e6), acquisitionAgeNs: '0',
      earliestUtcNs: String(milliseconds * 1e6), latestUtcNs: String((milliseconds + 10) * 1e6),
    },
  });
  const records = [reading(1, 200), reading(2, 1400), reading(3, 2800)];
  assert.equal(stableLowerInsidePresentation(records, 2n), undefined);
  assert.equal(stableLowerInsidePresentation(records, 3n), 1190);
});
