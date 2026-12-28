import assert from 'node:assert/strict';
import { appendFileSync, mkdtempSync, rmSync, truncateSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { storedBytesDuring } from './lib/click-store-trace.mjs';

test('a late click can be measured after the trace exceeds the whole-file read limit', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'click-trace-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, 'trace');
  writeFileSync(file, '');
  // A sparse prefix represents earlier browser traffic without writing gigabytes.
  truncateSync(file, 2 ** 32);
  appendFileSync(file, '101 read(3</service/runtime.sqlite3>, ""..., 8192) = 8192\n');
  const result = await storedBytesDuring(file, '/service', () => {
    appendFileSync(file, '102 pread64(3</service/runtime.sqlite3>, ""..., 4096, 0) = 4096\n');
    appendFileSync(file, '103 write(4</service/runtime.sqlite3-wal>, ""..., 32) = 32\n');
  });
  assert.deepEqual(result, { read: { database: 4096 }, written: { writeAheadLog: 32 } });
});

test('a completed measurement reports target misses without failing the run', async () => {
  const { clickCostResult } = await import('./lib/click-store-trace.mjs');
  const arms = [{ historyScale: 1, storedBytesPerAction: {
    fill: { actions: 5, goalMet: false, read: { max: 30322221 }, maxWithoutCheckpointCopy: 388026 },
  } }];
  const result = clickCostResult(arms);
  assert.deepEqual(result.overGoal, ['fill at history 1: read 30322221, wrote 388026']);
  assert.equal(result.exitCode, 0);
});
