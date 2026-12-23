import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const skill = new URL('../', import.meta.url);

function discover(request) {
  return JSON.parse(execFileSync(process.execPath, [
    'scripts/discover-family.mjs', '--catalog', 'templates/claude.synthetic.json',
    '--', request,
  ], { cwd: skill, encoding: 'utf8' }));
}

for (const [goal, requests] of [
  ['connectors', ['Check Claude connector status', 'Verify connector connection in Claude']],
  ['connector-install', ['Add a custom connector in Claude', 'Reconnect a connector in Claude']],
  ['connector-qualify', ['Test a Claude connector', 'Qualify a connector in Claude.ai']],
]) {
  test('Claude discovery routes ' + goal + ' to documented web guidance', () => {
    for (const request of requests) {
      const hit = discover(request);
      assert.equal(hit.status, 'matched', request);
      assert.equal(hit.capability.id, 'claude.' + goal);
      assert.equal(hit.evidenceScope, 'synthetic');
      assert.deepEqual(hit.guides.map((guide) => guide.ref), ['references/claude-connectors.md']);
      assert.deepEqual(hit.readiness.map(({ methodId, identityId, state }) =>
        [methodId, identityId, state]), [['claude.browser', 'claude.sample-personal', 'documented']]);
    }
  });
}

test('The skill routes to the guide returned by discovery', () => {
  const [guide] = discover('Inspect connectors in Claude').guides;
  assert.ok(readFileSync(new URL('SKILL.md', skill), 'utf8').includes('(' + guide.ref + ')'));
  assert.ok(readFileSync(new URL(guide.ref, skill), 'utf8').trim());
});
