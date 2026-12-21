import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const skill = fileURLToPath(new URL('../', import.meta.url));
const base = 'templates/automation-family.synthetic.json';
const extension = 'templates/family-development.synthetic.json';

function run(script, args, input) {
  return spawnSync(process.execPath, [script, ...args], { cwd: skill, encoding: 'utf8', input });
}

function discover(request, withExtension = true) {
  const options = withExtension ? ['--extension', extension] : [];
  const result = run('scripts/discover-family.mjs', ['--catalog', base, ...options, '--', request]);
  assert.equal(result.status, 0, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

function inspect(match, title, exitCode = 0) {
  const result = run('scripts/inspect-family-fixture.mjs', [title], JSON.stringify(match));
  assert.equal(result.status, exitCode, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

test('a discovered candidate reuses search and verifies an exact design without Teach', () => {
  const match = discover('Read design status in Poster Studio');
  assert.equal(match.status, 'matched');
  assert.equal(match.nextAction, 'inspect_fixture');
  assert.deepEqual(match.guides.map(({ id }) => id), ['poster-search', 'poster-status']);
  assert.equal(match.readiness[0].state, 'documented');

  const report = inspect(match, 'Spring Poster');
  assert.equal(report.evidenceScope, 'synthetic');
  assert.equal(report.outcome, 'verified');
  assert.equal(report.workspaceRef, 'fixture:identities/team');
  assert.equal(report.methodRef, 'fixture:methods/poster-browser');
  assert.deepEqual(report.observation, {
    resourceRef: 'fixture:designs/team-spring',
    title: 'Spring Poster',
    status: 'archived',
  });
  assert.deepEqual(report.limitations, [
    'installed_workflow_unverified',
    'peer_concurrency_unverified',
    'mutation_and_recovery_unverified',
  ]);
});

test('ambiguous and missing design titles produce no result or fallback action', () => {
  const match = discover('Read design status in Poster Studio');
  for (const [title, outcome] of [['Duplicate', 'ambiguous_design'], ['Unknown', 'design_missing']]) {
    const report = inspect(match, title, 1);
    assert.equal(report.outcome, outcome);
    assert.equal(report.observation, undefined);
  }
});

test('the fixture refuses local discovery and the original discovery interface still works', () => {
  const match = discover('Read design status in Poster Studio');
  const rejected = inspect({ ...match, evidenceScope: 'local' }, 'Spring Poster', 2);
  assert.deepEqual(rejected, { outcome: 'fixture_route_required' });

  const original = 'Find a design in Poster Studio';
  assert.deepEqual(discover(original), discover(original, false));
});
