import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const skill = fileURLToPath(new URL('../', import.meta.url));
const personal = 'chatgpt.sample-personal';
const team = 'chatgpt.sample-team';

function run(script, args, input) {
  return spawnSync(process.execPath, [script, ...args], { cwd: skill, encoding: 'utf8', input });
}

function discover(request) {
  const result = run('scripts/discover-family.mjs', [
    '--catalog', 'templates/chatgpt.synthetic.json',
    '--extension', 'templates/chatgpt-resources.synthetic.json',
    '--', request,
  ]);
  assert.equal(result.status, 0, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

function inspect(match, args, expectedExit = 0) {
  const result = run('scripts/inspect-chatgpt-resources.mjs', args, JSON.stringify(match));
  assert.equal(result.status, expectedExit, result.stdout || result.stderr);
  return JSON.parse(result.stdout);
}

test('a named GPT resolves to the stable reference in the selected workspace', () => {
  const match = discover('Find a named custom GPT in ChatGPT');
  assert.equal(match.status, 'matched');
  assert.equal(match.guides[0].ref, 'references/chatgpt-resources.md');
  const sampleTitle = 'Sample Reviewer';
  const report = inspect(match, [team, sampleTitle]);
  assert.equal(report.evidenceScope, 'synthetic');
  assert.equal(report.outcome, 'resolved');
  assert.equal(report.workspaceRef, 'fixture:identities/chatgpt.sample-team');
  assert.deepEqual(report.resource, {
    kind: 'custom_gpt',
    title: sampleTitle,
    resourceRef: 'fixture:chatgpt-gpts/team-sample-reviewer',
  });
  assert.equal(
    inspect(match, [personal, sampleTitle]).resource.resourceRef,
    'fixture:chatgpt-gpts/personal-sample-reviewer',
  );
});

test('a scoped Project listing withholds inaccessible and foreign resources', () => {
  const match = discover('List Projects in ChatGPT');
  const listing = inspect(match, [team]);
  assert.equal(listing.outcome, 'listed');
  assert.deepEqual(listing.resources, [{
    kind: 'project',
    title: 'Sample Roadmap',
    resourceRef: 'fixture:chatgpt-projects/team-sample-roadmap',
  }]);
  assert.deepEqual(inspect(match, [team, 'Sample Roadmap']).resource, listing.resources[0]);

  const hidden = inspect(match, [team, 'Restricted Project'], 1);
  const absent = inspect(match, [team, 'Unlisted Project'], 1);
  assert.equal(hidden.outcome, 'resource_missing');
  assert.deepEqual(hidden, absent);
  assert.deepEqual(
    inspect(match, [team, 'Sample Roadmap', 'fixture:chatgpt-projects/personal-sample-roadmap'], 1),
    absent,
  );
});

test('duplicate GPT names require a confirmed stable reference from the selected workspace', () => {
  const match = discover('List custom GPTs in ChatGPT');
  const title = 'Twin Reviewer';
  const first = 'fixture:chatgpt-gpts/team-twin-reviewer-a';
  const second = 'fixture:chatgpt-gpts/team-twin-reviewer-b';
  const ambiguous = inspect(match, [team, title], 1);
  assert.equal(ambiguous.outcome, 'ambiguous_resource');
  assert.equal(ambiguous.resource, undefined);
  assert.deepEqual(ambiguous.candidates.map(({ resourceRef }) => resourceRef), [first, second]);

  const selected = inspect(match, [team, title, second]);
  assert.equal(selected.outcome, 'resolved');
  assert.equal(selected.resource.resourceRef, second);
  assert.equal(inspect(match, [personal, title, second], 1).outcome, 'resource_missing');
});

test('fixture inspection requires synthetic discovery and an eligible workspace', () => {
  const match = discover('Find a custom GPT in ChatGPT');
  assert.deepEqual(inspect({ ...match, evidenceScope: 'local' }, [team], 2), {
    outcome: 'fixture_route_required',
  });
  assert.deepEqual(inspect(match, ['chatgpt.other-workspace'], 2), {
    outcome: 'fixture_route_required',
  });
});
