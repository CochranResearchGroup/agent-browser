#!/usr/bin/env node
/** Run the synthetic desktop storage test under strace on Linux.
 * Pass the absolute path of the compiled CLI unit-test executable.
 * The fixture uses WAL size observations to delimit warm-up, small and
 * large-store actions. Setup and checkpoint writes fall outside the samples.
 */
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { isAbsolute, join } from 'node:path';
import { storedBytes } from './lib/click-store-trace.mjs';

const binary = process.argv[2];
assert(binary && isAbsolute(binary), 'Pass an absolute CLI test binary path');
const root = realpathSync(mkdtempSync(join(tmpdir(), 'desktop-cost-')));
try {
  const trace = join(root, 'calls');
  execFileSync('strace', [
    '-f', '-y', '-s', '0', '-e', 'trace=statx,read,pread64,readv,preadv,preadv2,write,pwrite64,writev,pwritev,pwritev2',
    '-o', trace, binary, '--exact',
    'native::browser_idle_retirement_store::tests::desktop_click_storage_does_not_scale_with_history',
    '--test-threads=1',
  ], { env: { ...process.env, TMPDIR: root, RUST_MIN_STACK: '16777216' } });
  const slices = readFileSync(trace, 'utf8').split(/^.*statx\(.*runtime.sqlite3-wal".*$/gm);
  assert.equal(slices.length, 7, 'Expected start and end of three desktop storage samples');
  const sum = (bytes) => Object.values(bytes).reduce((total, value) => total + value, 0);
  const sample = (slice) => {
    const { read, written } = storedBytes(slice, root + '/');
    assert(sum(read) > 0 && sum(written) > 0, 'Missing desktop storage I/O');
    return { read: sum(read), written: sum(written), checkpoint: written.database ?? 0 };
  };
  const small = sample(slices[3]);
  const large = sample(slices[5]);
  console.log(JSON.stringify({ small, large, targetBytes: 65536 }));
  // Allow index growth and receipt eviction. The failure is a return to
  // reading or rewriting history, not a small miss of the per-action target.
  for (const side of ['read', 'written']) {
    assert(large[side] <= small[side] + 65536, 'Desktop custody I/O grew with retained history');
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
