/** Count stored bytes read and written by running processes, on every thread.
 * strace reports each call with its file, so this covers SQLite pages, the
 * write-ahead log and plain JSON files, whichever thread touches them.
 */
import { createReadStream, statSync } from 'node:fs';
import { basename } from 'node:path';

const CALLS = 'read,pread64,readv,preadv,preadv2,write,pwrite64,writev,pwritev,pwritev2';

function category(path) {
  const name = basename(path);
  if (name === 'runtime.sqlite3') return 'database';
  if (name === 'runtime.sqlite3-wal') return 'writeAheadLog';
  if (name.startsWith('runtime.sqlite3-')) return 'databaseOther';
  return path.includes('control') ? 'controlFiles' : 'otherFiles';
}

/** Sum completed calls on files under `root`. Interrupted calls span two lines. */
export function storedBytes(trace, root) {
  const pending = new Map();
  const totals = { read: {}, written: {} };
  for (const line of trace.split('\n')) {
    const [, thread, call] = /^(?:\[pid\s+)?(\d+)\]?\s+(.*)$/.exec(line) ?? [];
    if (!call) continue;
    let text = call;
    if (text.endsWith('<unfinished ...>')) {
      pending.set(thread, text);
      continue;
    }
    if (text.startsWith('<... ')) {
      text = `${pending.get(thread) ?? ''}${text}`;
      pending.delete(thread);
    }
    const [, name, path] = /^(\w+)\(\d+<([^>]*)>/.exec(text) ?? [];
    const size = Number(/ = (\d+)\s*$/.exec(text)?.[1] ?? 0);
    if (!path?.startsWith(root) || !size) continue;
    const side = totals[name.includes('write') ? 'written' : 'read'];
    const key = category(path);
    side[key] = (side[key] ?? 0) + size;
  }
  return totals;
}

/** Arguments that run a command, and everything it starts, under strace. */
export const traceArguments = (file, command) => ['-f', '-y', '-s', '0', '--seccomp-bpf', '-o', file, '-e', `trace=${CALLS}`, ...command];

/** Bytes stored under `root` while `action` runs, from a growing trace file. */
export async function storedBytesDuring(file, root, action) {
  const start = statSync(file).size;
  await action();
  const end = statSync(file).size;
  if (end < start) throw new Error('Click trace was truncated during measurement');
  if (end === start) return storedBytes('', root);
  const chunks = createReadStream(file, { start, end: end - 1, encoding: 'utf8' });
  let trace = '';
  for await (const chunk of chunks) trace += chunk;
  return storedBytes(trace, root);
}

/** Budget misses are diagnostic. Missing action samples invalidate the run. */
export function clickCostResult(arms) {
  const actions = arms.flatMap((arm) => Object.entries(arm.storedBytesPerAction)
    .map(([name, cost]) => ({ name, cost, scale: arm.historyScale })));
  const overGoal = actions.filter(({ cost }) => cost.actions && !cost.goalMet)
    .map(({ name, cost, scale }) => `${name} at history ${scale}: read ${cost.read.max}, wrote ${cost.maxWithoutCheckpointCopy}`);
  return { overGoal, exitCode: actions.length && actions.every(({ cost }) => cost.actions > 0 && (cost.read.max > 0 || cost.maxWithoutCheckpointCopy > 0)) ? 0 : 1 };
}
