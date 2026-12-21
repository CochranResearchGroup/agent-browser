import { randomUUID } from 'node:crypto';
import {
  closeSync, constants, existsSync, fsyncSync, fstatSync, linkSync, lstatSync, openSync,
  readFileSync, readdirSync, realpathSync, unlinkSync, writeFileSync,
} from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { evaluateReadiness } from './family-readiness.mjs';
import { evaluateMaintenance as projectMaintenance, validateMaintenanceSchedule } from './family-maintenance-core.mjs';

export { validateMaintenanceSchedule };

export function evaluateMaintenance(input) {
  return projectMaintenance(input, evaluateReadiness);
}

function privateDirectory(directory) {
  if (typeof directory !== 'string' || !isAbsolute(directory)) throw new Error('private_schedule_directory_required');
  let stat;
  try {
    stat = lstatSync(directory);
  } catch {
    throw new Error('private_schedule_directory_required');
  }
  if (!stat.isDirectory() || stat.uid !== process.geteuid?.() || (stat.mode & 0o777) !== 0o700) {
    throw new Error('private_schedule_directory_required');
  }
}

function snapshot(revision, schedule) {
  return { schemaVersion: 1, revision, schedule, status: 'configured_only' };
}

/** Read the latest atomically published configuration in an existing private directory. */
export function readMaintenanceSchedule(directory) {
  privateDirectory(directory);
  let revision = 0;
  for (const name of readdirSync(directory)) {
    const match = /^schedule-([1-9]\d*)\.json$/.exec(name);
    if (!match) continue;
    const number = Number(match[1]);
    if (!Number.isSafeInteger(number)) throw new Error('invalid_schedule_revision');
    revision = Math.max(revision, number);
  }
  if (revision === 0) return snapshot(0, { enabled: false, intervalMinutes: 1440, checkIds: [] });

  const fd = openSync(join(directory, `schedule-${revision}.json`), constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.uid !== process.geteuid?.() || (stat.mode & 0o777) !== 0o600) {
      throw new Error('private_schedule_file_required');
    }
    const record = JSON.parse(readFileSync(fd, 'utf8'));
    if (record?.schemaVersion !== 1 || record.revision !== revision || record.status !== 'configured_only') {
      throw new Error('invalid_schedule_revision');
    }
    return snapshot(revision, validateMaintenanceSchedule(record.schedule));
  } finally {
    closeSync(fd);
  }
}

/** Publish exactly one new private revision or reject a concurrent/stale update. */
export function writeMaintenanceSchedule(directory, input) {
  const { expectedRevision, schedule } = input ?? {};
  const validated = validateMaintenanceSchedule(schedule);
  if (!Number.isSafeInteger(expectedRevision) || expectedRevision < 0 || expectedRevision === Number.MAX_SAFE_INTEGER) {
    throw new Error('invalid_schedule_revision');
  }
  if (readMaintenanceSchedule(directory).revision !== expectedRevision) throw new Error('schedule_revision_conflict');

  const revision = expectedRevision + 1;
  const next = snapshot(revision, validated);
  const temp = join(directory, `.schedule-${randomUUID()}.tmp`);
  const fd = openSync(temp, 'wx', 0o600);
  try {
    writeFileSync(fd, JSON.stringify(next) + '\n');
    fsyncSync(fd);
    try {
      linkSync(temp, join(directory, `schedule-${revision}.json`));
    } catch (error) {
      if (error.code === 'EEXIST') throw new Error('schedule_revision_conflict');
      throw error;
    }
  } finally {
    closeSync(fd);
    unlinkSync(temp);
  }
  return next;
}

function stdin() {
  try {
    return JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    throw new Error('invalid_json');
  }
}

function run([operation, directory, ...extra]) {
  if (extra.length === 0) {
    if (operation === 'report' && directory === undefined) return evaluateMaintenance(stdin());
    if (operation === 'schedule-read' && directory !== undefined) return readMaintenanceSchedule(directory);
    if (operation === 'schedule-write' && directory !== undefined) return writeMaintenanceSchedule(directory, stdin());
  }
  throw new Error('invalid_arguments');
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    console.log(JSON.stringify(run(process.argv.slice(2))));
  } catch (error) {
    const code = /^[a-z][a-z0-9_]*$/.test(error.message) ? error.message : 'maintenance_input_or_storage_error';
    console.log(JSON.stringify({ status: 'invalid_input', code }));
    process.exitCode = 2;
  }
}
