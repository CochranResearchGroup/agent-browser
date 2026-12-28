import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { appendFileSync, readFileSync, mkdtempSync, rmSync, truncateSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import { storedBytesDuring } from './lib/click-store-trace.mjs';
import * as sessionHistory from './lib/synthetic-session-history.mjs';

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

test('click input sizes use the addressed binding and browser control header separately from legacy files', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'click-record-sizes-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const store = join(dir, 'runtime.sqlite3');
  const db = new DatabaseSync(store);
  try {
    db.exec('CREATE TABLE session_records(collection TEXT, owner TEXT, key TEXT, json TEXT)');
    db.exec('CREATE TABLE browser_control(browser TEXT PRIMARY KEY, header TEXT)');
    db.prepare('INSERT INTO browser_control VALUES (?,?)').run(
      'host-control-' + createHash('sha256').update('browser').digest('hex'), '{"epoch":2}');
    const put = db.prepare('INSERT INTO session_records VALUES (?, ?, ?, ?)');
    put.run('sessions', '', 'task', '{"browserId":"browser"}');
    put.run('sessions', '', 'unbound', '{"browserId":"other"}');
    put.run('hostPolicies', '', 'revision', '1');
    put.run('hostPolicies', 'taskOverrides', 'task', '{"label":"é"}');
    put.run('hostBindings', '', 'task', '{"host":"é"}');
    put.run('hostBindings', '', 'peer', '{"host":"do not count this peer"}');
  } finally {
    db.close();
  }
  const browserHash = createHash('sha256').update('browser').digest('hex');
  writeFileSync(join(dir, `host-control-${browserHash}.json`), '{"epoch":1}');
  writeFileSync(join(dir, 'host-control-unrelated.json'), '{"wrong":"unrelated browser"}');

  const hostPolicy = { records: 2, bytes: 1 + Buffer.byteLength('{"label":"é"}') };
  assert.deepEqual(sessionHistory.clickInputRecordSizes(store, 'task'), {
    hostPolicy,
    hostBindingBytes: Buffer.byteLength('{"host":"é"}'),
    controlHeaderBytes: Buffer.byteLength('{"epoch":2}'),
    controlFileBytes: Buffer.byteLength('{"epoch":1}'),
  });
  assert.deepEqual(sessionHistory.clickInputRecordSizes(store, 'unbound'), {
    hostPolicy, hostBindingBytes: null, controlHeaderBytes: null, controlFileBytes: null,
  });
  assert.throws(() => sessionHistory.clickInputRecordSizes(store, 'missing'), /no browser for measured task/i);
});

test('traced actions with no matching store traffic invalidate the measurement', async () => {
  const { clickCostResult } = await import('./lib/click-store-trace.mjs');
  const cost = { actions: 5, goalMet: true, read: { max: 0 }, maxWithoutCheckpointCopy: 0 };
  assert.equal(clickCostResult([{ historyScale: 1, storedBytesPerAction: { click: cost } }]).exitCode, 1);
});

test('the history benchmark seeds ordered rows and preserves retained history', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'click-history-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const path = join(dir, 'runtime.sqlite3');
  const db = new DatabaseSync(path);
  try {
    db.exec('CREATE TABLE state_documents(kind TEXT PRIMARY KEY,schema_version TEXT,json TEXT)');
    db.exec(readFileSync(new URL('../cli/src/native/browser_session_records.sql', import.meta.url), 'utf8'));
    db.exec(`CREATE TABLE task_receipt_lifetimes(task_id,request_id,issued,ended,window_ms,exhausted,needs_investigation,native_input);
      INSERT INTO session_metadata VALUES ('browser_session_state','v1','{}');
      INSERT INTO session_records(collection,owner,key,json) VALUES ('taskOperations','task','request','{}');
      INSERT INTO session_history_rows VALUES ('tabHistory','',0,'{"id":"saved"}');`);
    const before = sessionHistory.sessionStateBytes(path);
    sessionHistory.addSyntheticHistory(path, 0.001);
    assert(sessionHistory.sessionStateBytes(path) > before);
    assert.equal(sessionHistory.sessionRecordSizes(path).tabHistory.records, 2);
    assert.equal(db.prepare('SELECT json FROM session_history_rows WHERE ordinal=0 AND collection=?').get('tabHistory').json, '{"id":"saved"}');
    assert.equal(db.prepare('SELECT count(*) AS n FROM state_documents').get().n, 0);
  } finally {
    db.close();
  }
});
