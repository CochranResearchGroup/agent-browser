import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const root = new URL('../', import.meta.url);
const read = path => readFileSync(new URL(path, root), 'utf8');
const guide = read('references/service-troubleshooting.md');

for (const entry of ['SKILL.md', 'references/claude-connectors.md',
  'references/chatgpt-plugins.md', 'references/cli-and-service.md']) {
  test(entry + ' routes to profile selection before opening a browser', () => {
    const source = read(entry);
    const section = entry.endsWith('cli-and-service.md')
      ? source.split('## Account and service lookup')[1].split('\n## ')[0]
      : source.slice(0, 1500);
    assert.match(section, /\]\((?:references\/)?service-troubleshooting\.md#select-an-existing-profile\)/);
    assert.match(guide, /^## Select an existing profile$/m);
  });
}

test('account-only matches require observation before use', () => {
  assert.match(guide, /profiles lookup --account-id .*--target-service-id/);
  assert.match(guide, /account_match[\s\S]+candidate[\s\S]+profileMode[\s\S]+account menu/);
  assert.match(guide, /multiple candidates/i);
});

test('selector recovery requires physical identity and no conflicting owner', () => {
  assert.match(guide, /browser_session_profile_selector_conflict[\s\S]+realpath[\s\S]+owner[\s\S]+--runtime-profile/);
  assert.match(guide, /different director/i);
});
