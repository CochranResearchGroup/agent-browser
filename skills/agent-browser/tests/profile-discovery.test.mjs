import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const root = new URL('../', import.meta.url);
const destination = new URL('references/service-troubleshooting.md#select-an-existing-profile', root);

for (const entry of [
  'SKILL.md',
  'references/claude-connectors.md',
  'references/chatgpt-plugins.md',
  'references/cli-and-service.md',
]) {
  test(`${entry} links to profile selection before task creation`, () => {
    const file = new URL(entry, root);
    const source = readFileSync(file, 'utf8');
    const section = entry.endsWith('cli-and-service.md')
      ? source.split('## Account and service lookup')[1].split('\n## ')[0]
      : source;
    const intro = section.split(/\bbrowser_open\b|^## /m)[0];
    const links = Array.from(intro.matchAll(/\]\(([^)]+)\)/g), match => new URL(match[1], file));
    const link = links.find(url => url.href === destination.href);
    assert.ok(link, 'Missing profile selection link before first section or open');
    const headings = readFileSync(link, 'utf8').matchAll(/^## (.+)$/gm);
    const anchors = Array.from(headings, match => '#' + match[1].toLowerCase().replaceAll(' ', '-'));
    assert.ok(anchors.includes(link.hash), 'Broken profile selection anchor');
  });
}
