/** Fill a disposable, stopped Browser Runtime store with synthetic history.
 * Only record counts and field shapes follow a real long-used store.
 * Every name, address and identifier here is generated.
 */
import assert from 'node:assert/strict';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import { statSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const HOUR_MS = 3_600_000;
const FULL_COUNTS = Object.freeze({ sessions: 1268, tabs: 1340, navigations: 635, handoffs: 1476, operations: 856 });
const hex = (bytes) => randomBytes(bytes).toString('hex');

/** Records are stored compactly with sorted keys, as the runtime writes them. */
const canonical = (value) => JSON.stringify(value, (_, item) => item && typeof item === 'object' && !Array.isArray(item)
  ? Object.fromEntries(Object.entries(item).sort(([a], [b]) => (a < b ? -1 : 1))) : item);

/** Live records, links, actions and ordered history records together. */
export function sessionStateBytes(path) {
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    return db.prepare(`SELECT (SELECT coalesce(sum(length(CAST(json AS BLOB))),0) FROM session_history_rows)
      + (SELECT coalesce(sum(length(CAST(json AS BLOB))),0) FROM session_records) AS bytes`).get().bytes;
  } finally {
    db.close();
  }
}

/** Count and size of each kind of record. */
export function sessionRecordSizes(path) {
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    return Object.fromEntries(db.prepare(`SELECT collection, count(*) AS records, max(length(CAST(json AS BLOB))) AS largestBytes,
      sum(length(CAST(json AS BLOB))) AS bytes FROM session_records WHERE collection<>'field' GROUP BY collection
      UNION ALL SELECT collection, count(*), max(length(CAST(json AS BLOB))), sum(length(CAST(json AS BLOB)))
        FROM session_history_rows GROUP BY collection
      UNION ALL SELECT kind, 1, length(CAST(json AS BLOB)), length(CAST(json AS BLOB)) FROM state_documents
      UNION ALL SELECT 'field:' || key, 1, length(CAST(json AS BLOB)), length(CAST(json AS BLOB)) FROM session_records WHERE collection='field'`)
      .all().map(({ collection, ...size }) => [collection, size]));
  } finally {
    db.close();
  }
}

/**
 * Size the click's control inputs without reading their content. Host policy
 * is the persisted collection reconstructed for a hosted dispatch.
 */
export function clickInputRecordSizes(path, taskId) {
  const db = new DatabaseSync(path, { readOnly: true });
  try {
    const input = db.prepare(`SELECT json_extract(s.json, '$.browserId') AS browserId,
      length(CAST(b.json AS BLOB)) AS hostBindingBytes
      FROM session_records s LEFT JOIN session_records b
        ON b.collection='hostBindings' AND b.owner='' AND b.key=s.key
      WHERE s.collection='sessions' AND s.owner='' AND s.key=?`).get(taskId);
    assert(typeof input?.browserId === 'string' && input.browserId, 'No browser for measured task');
    const hostPolicy = db.prepare(`SELECT count(*) AS records, coalesce(sum(length(CAST(json AS BLOB))), 0) AS bytes
      FROM session_records WHERE collection='hostPolicies'`).get();
    const browserHash = createHash('sha256').update(input.browserId).digest('hex');
    const header = db.prepare('SELECT length(CAST(header AS BLOB)) AS bytes FROM browser_control WHERE browser=?')
      .get(`host-control-${browserHash}`);
    const control = statSync(join(dirname(path), `host-control-${browserHash}.json`), { throwIfNoEntry: false });
    return {
      hostPolicy: { records: hostPolicy.records, bytes: hostPolicy.bytes },
      hostBindingBytes: input.hostBindingBytes,
      controlHeaderBytes: header?.bytes ?? null,
      controlFileBytes: control?.size ?? null,
    };
  } finally {
    db.close();
  }
}

/** The store must already hold one completed operation, which is the template. */
export function addSyntheticHistory(path, scale) {
  assert(scale > 0 && scale <= 10, 'Use a history scale above 0 and up to 10');
  const count = (kind) => Math.max(1, Math.floor(FULL_COUNTS[kind] * scale));
  const db = new DatabaseSync(path);
  try {
    db.exec('BEGIN IMMEDIATE');
    const state = {};
    const shape = JSON.parse(db.prepare("SELECT shape FROM session_metadata WHERE kind='browser_session_state'").get().shape);
    const original = db.prepare("SELECT json FROM session_records WHERE collection='taskOperations' AND key<>'' LIMIT 1").get();
    assert(original, 'Complete one click before adding synthetic history');
    const template = JSON.parse(original.json);
    const record = db.prepare('INSERT INTO session_records(collection,owner,key,json) VALUES(?,?,?,?)');
    const start = Date.now() - 72 * HOUR_MS;
    const profiles = Array.from({ length: 20 }, (_, i) => `synthetic-${String(i).padStart(11, '0')}`);
    const browsers = Array.from({ length: 200 }, (_, i) => `browser:${profiles[i % 20]}:${randomUUID()}`);
    const owner = (i) => ({ browserId: browsers[i % 200], profileId: profiles[i % 20] });

    const sessions = Array.from({ length: count('sessions') }, () => `session:workflow-${hex(27)}:t:1`);
    (state.sessionHistory ??= []).push(...sessions.map((id, i) => {
      const at = start + i * 60_000;
      return { ...owner(i), id, name: `synthetic-${hex(15)}`, createdAtMs: at, lastActivityAtMs: at + 40_000, endedAtMs: at + 50_000, reason: 'explicit_close' };
    }));
    const tabs = Array.from({ length: count('tabs') }, () => hex(16).toUpperCase());
    (state.tabHistory ??= []).push(...tabs.map((id, i) => {
      const at = start + i * 50_000;
      const session = i % sessions.length;
      return { ...owner(session), id, targetId: id, sessionId: sessions[session], createdAtMs: at, lastActivityAtMs: at + 40_000, closedAtMs: at + 50_000, reason: 'session_ended', sessionEndReason: 'explicit_close' };
    }));
    state.navigationHistory ??= [];
    for (let i = 0; i < count('navigations'); i++) {
      const session = i % sessions.length;
      const tab = tabs[i % tabs.length];
      state.navigationHistory.push({ ...owner(session), sessionId: sessions[session], tabId: tab, targetId: tab, url: `https://example.test/${hex(20)}`, visitedAtMs: start + i * 50_000 + 1000 });
    }
    state.navigationHistory.sort((a, b) => a.visitedAtMs - b.visitedAtMs);
    for (let i = 0; i < count('handoffs'); i++) {
      const id = randomUUID();
      const session = i % sessions.length;
      const at = start + i * 50_000;
      let nativeObservation = null;
      if (i % 5 === 0) {
        const target = { assignmentId: `assignment:${hex(17)}`, desktopId: randomUUID(), lifecycleGeneration: 1, registrationId: `registration:${hex(16)}`, viewingDesktopId: randomUUID(), viewingGeneration: 1 };
        const digest = hex(32);
        nativeObservation = {
          idempotencyKey: id, providerTarget: target, targetDigest: digest,
          observation: { application: 'agent-browser', clock: { bootId: randomUUID(), elapsedMs: 1000 + i }, correlationId: hex(32), lifetimeMs: 1000, requestDigest: digest, target, targetDigest: digest, used: null },
        };
      }
      record.run('remoteViewTabHandoffs', '', id, canonical({
        id, sessionId: sessions[session], tabId: tabs[i % tabs.length], createdAtMs: at, expiresAtMs: at + 24 * HOUR_MS, targetExpired: true, nativeObservation,
        resume: {
          disposablePolicyId: 'default', profileId: profiles[session % 20], sessionName: `synthetic-${hex(20)}`, url: `https://example.test/${hex(30)}`,
          taskMetadata: { agentName: `synthetic-${hex(20)}`, attribution: 'explicit', createdAtMs: at, firstHumanUseAtMs: null, humanName: null, jobId: null, originKind: null, purpose: null, requestId: null, serviceName: 'synthetic-service', taskName: null },
        },
      }));
    }
    const lifetime = db.prepare(`INSERT INTO task_receipt_lifetimes(task_id,request_id,issued,ended,window_ms,exhausted,needs_investigation,native_input)
      VALUES(?,?,1,1,?,0,0,0)`);
    for (let i = 0; i < count('operations'); i++) {
      const session = Math.floor(i / 7) % sessions.length;
      const tab = tabs[session % tabs.length];
      const requestId = `r1~1~${randomUUID()}`;
      const at = start + i * 60_000;
      record.run('taskOperations', sessions[session], requestId, canonical({ ...template, ...owner(session), requestId, taskId: sessions[session], tabId: tab, targetId: tab, createdAtMs: at, completedAtMs: at + 3000, fingerprint: hex(32) }));
      lifetime.run(sessions[session], requestId, 7 * 24 * HOUR_MS);
    }
    const next = db.prepare("SELECT coalesce(max(ordinal), -1) + 1 AS start FROM session_history_rows WHERE collection=? AND owner=''");
    const append = db.prepare("INSERT INTO session_history_rows(collection,owner,ordinal,json) VALUES(?,'',?,?)");
    for (const [collection, rows] of Object.entries(state)) {
      shape[collection] ??= [];
      const { start } = next.get(collection);
      rows.forEach((row, i) => append.run(collection, start + i, canonical(row)));
    }
    db.prepare("UPDATE session_metadata SET shape=? WHERE kind='browser_session_state'").run(canonical(shape));
    db.exec('COMMIT');
  } finally {
    db.close();
  }
}
