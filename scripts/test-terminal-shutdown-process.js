import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { assertHostExited } from './lib/terminal-shutdown-process.js';

test('terminal shutdown acceptance requires original host exit before cleanup', (t) => {
  const proc = mkdtempSync(join(tmpdir(), 'terminal-shutdown-proc-'));
  t.after(() => rmSync(proc, { recursive: true, force: true }));
  const host = { pid: 31, start: '781', executable: '/fixture/agent-browser' };
  const process = join(proc, String(host.pid));
  mkdirSync(process);
  const stat = join(process, 'stat');
  const observe = (state, start) => writeFileSync(
    stat, `31 (fixture host) ${[state, ...Array(18).fill('0'), start, '0'].join(' ')}\n`,
  );

  // The original host is live even though /proc/PID/exe is unavailable.
  observe('S', '781');
  assert.throws(() => assertHostExited(host, proc), /Original owner exits/);

  // A malformed birth observation is inconclusive, even if exe is also missing.
  writeFileSync(stat, '31 (fixture host) S');
  assert.throws(() => assertHostExited(host, proc), /Invalid process stat/);

  observe('Z', '781');
  assert.doesNotThrow(() => assertHostExited(host, proc));
  observe('S', '782');
  assert.doesNotThrow(() => assertHostExited(host, proc));
  rmSync(process, { recursive: true });
  assert.doesNotThrow(() => assertHostExited(host, proc));
});
