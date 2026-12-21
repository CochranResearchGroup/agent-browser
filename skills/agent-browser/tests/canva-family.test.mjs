import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const skill = fileURLToPath(new URL('../', import.meta.url));

function run(script, args, input) {
  return spawnSync(process.execPath, [script, ...args], { cwd: skill, encoding: 'utf8', input });
}

function discover() {
  const result = run('scripts/discover-family.mjs', [
    '--catalog', 'templates/automation-family.synthetic.json',
    '--extension', 'templates/canva-family.synthetic.json',
    '--', 'Look up a named design in Canva',
  ]);
  assert.equal(result.status, 0, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

function inspect(match, args, expectedExit) {
  const result = run('scripts/inspect-family-fixture.mjs', args, JSON.stringify(match));
  assert.equal(result.status, expectedExit, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

test('Canva discovery resolves a named design through a workspace-scoped fixture', () => {
  const match = discover();
  assert.equal(match.status, 'matched');
  assert.equal(match.nextAction, 'inspect_fixture');
  assert.equal(match.readiness[0].state, 'documented');
  assert.equal(match.methods[0].kind, 'api');
  assert.equal(match.guides[0].ref, 'references/canva-family.md');

  const report = inspect(match, ['Sample Cover'], 0);
  assert.equal(report.evidenceScope, 'synthetic');
  assert.equal(report.outcome, 'verified');
  assert.equal(report.workspaceRef, 'fixture:identities/canva-studio');
  assert.deepEqual(report.observation, {
    resourceRef: 'fixture:designs/canva-studio-cover',
    title: 'Sample Cover',
  });
});

test('same-workspace duplicate titles require a confirmed design reference', () => {
  const match = discover();
  const ambiguous = inspect(match, ['Twin Cover'], 1);
  assert.equal(ambiguous.outcome, 'ambiguous_design');
  assert.equal(ambiguous.observation, undefined);

  const confirmed = inspect(match, ['Twin Cover', 'fixture:designs/canva-twin-b'], 0);
  assert.equal(confirmed.outcome, 'verified');
  assert.equal(confirmed.observation.resourceRef, 'fixture:designs/canva-twin-b');

  const wrongWorkspace = inspect(match, ['Sample Cover', 'fixture:designs/canva-personal-cover'], 1);
  assert.equal(wrongWorkspace.outcome, 'design_missing');
  assert.equal(wrongWorkspace.observation, undefined);

  const mismatchedReadback = inspect(match, ['Stale Cover'], 1);
  assert.equal(mismatchedReadback.outcome, 'details_unverified');
  assert.equal(mismatchedReadback.observation, undefined);
});
