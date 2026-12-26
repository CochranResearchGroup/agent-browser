import assert from 'node:assert/strict';
import { readFileSync, readlinkSync } from 'node:fs';
import { join } from 'node:path';

export function procIdentity(pid, procRoot = '/proc') {
  try {
    const base = join(procRoot, String(pid));
    const stat = readFileSync(join(base, 'stat'), 'utf8');
    const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    if (fields[0] === 'Z') return null;
    return {
      pid,
      start: fields[19],
      executable: readlinkSync(join(base, 'exe')),
      argv: readFileSync(join(base, 'cmdline'), 'utf8').split('\0'),
    };
  } catch { return null; }
}
export function sameProcess(saved, procRoot = '/proc') {
  const current = procIdentity(saved.pid, procRoot);
  return current?.start === saved.start && current?.executable === saved.executable;
}
export function assertHostExited(host, procRoot = '/proc') {
  assert(!stillRunning(host, procRoot), 'Original owner exits');
}

// /proc/PID/exe can disappear while the same process is still alive.
export function stillRunning({ pid, start }, procRoot = '/proc') {
  let stat;
  try {
    stat = readFileSync(join(procRoot, String(pid), 'stat'), 'utf8');
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ESRCH') return false;
    throw error;
  }
  const end = stat.lastIndexOf(') ');
  const fields = stat.slice(end + 2).trim().split(/\s+/);
  assert(end !== -1 && /^[A-Za-z]$/.test(fields[0]) && /^\d+$/.test(fields[19] ?? ''),
    `Invalid process stat for PID ${pid}`);
  return fields[19] === start && !['Z', 'X', 'x'].includes(fields[0]);
}
