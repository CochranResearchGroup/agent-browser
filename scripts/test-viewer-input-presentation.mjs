import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { inputTimingQualified, watchPixel } from './lib/viewer-input-presentation.js';

// Run the real X11 checks only against a task-owned authenticated display.
if (process.env.AGENT_BROWSER_TEST_PRIVATE_VIEWER_DISPLAY !== '1') {
  const result = spawnSync('xvfb-run', [
    '-a', '-n', '310', '-s', '-screen 0 320x200x24 -nolisten tcp -noreset',
    process.execPath, '--test', fileURLToPath(import.meta.url),
  ], {
    env: { ...process.env, AGENT_BROWSER_TEST_PRIVATE_VIEWER_DISPLAY: '1' },
    stdio: 'inherit',
  });
  if (result.error) throw result.error;
  process.exit(result.status ?? 1);
}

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
  assert(process.env.AGENT_BROWSER_TEST_PRIVATE_VIEWER_DISPLAY === '1');
  const color = (value) => execFileSync('xsetroot', ['-solid', value]);
  const target = [25, 135, 70];
  color('#102030');
  const witness = watchPixel(process.env, 20, 20, { timeoutMs: 700 });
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
  assert(process.env.AGENT_BROWSER_TEST_PRIVATE_VIEWER_DISPLAY === '1');
  execFileSync('xsetroot', ['-solid', '#198746']);
  const witness = watchPixel(process.env, 20, 20, { timeoutMs: 500 });
  try {
    await assert.rejects(witness.arm([25, 135, 70]), /before input/);
  } finally {
    await witness.close();
  }
});

test('an input that never paints fails within the observer deadline', async () => {
  assert(process.env.AGENT_BROWSER_TEST_PRIVATE_VIEWER_DISPLAY === '1');
  execFileSync('xsetroot', ['-solid', '#102030']);
  const witness = watchPixel(process.env, 20, 20, { timeoutMs: 500 });
  try {
    await witness.arm([25, 135, 70]);
    await assert.rejects(witness.read(), /expected color.*after input.*last pixel.*16, 32, 48/i);
  } finally {
    await witness.close();
  }
});
