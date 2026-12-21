import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

// Only reviewed vocabulary crosses the export boundary. Observations can
// contain private annotations and are never spread into the result.
const procedures = {
  model: 'Keep the current model unless selection was requested. Verify an explicit choice before submitting.',
  completion: 'Match the conversation and turn, then verify a final assistant answer after the last tool result.',
  artifact: 'Bind the download to its turn. Verify each expected file and preserve earlier successful downloads.',
  recovery: 'Reattach read-only to the original conversation and turn. Reconcile before any further submission.',
  compatibility: 'Check profile, pinned browser build and required controls before opening a task. Preserve peer tabs.',
  failure: 'Distinguish missing controls, lost observation, incomplete output and uncertain effects. Record the last verified step.',
};
const kinds = new Set(['guide', 'skill', 'provider', 'historical']);
const states = new Set(['available', 'unavailable', 'conflict']);

export function inventory(records) {
  if (!Array.isArray(records)) throw new TypeError('Expected an observation list');
  return Object.fromEntries(Object.entries(procedures).map(([topic, procedure]) => {
    const matches = records.filter(row =>
      row?.topic === topic && kinds.has(row.source) && states.has(row.status)
    );
    const sources = [...new Set(matches.map(row => row.source))].sort();
    const observations = new Set(matches.map(row => row.source + ':' + row.status));
    const statuses = new Set(matches.map(row => row.status));
    let gap = 'unobserved';
    if (statuses.has('conflict') || statuses.size > 1) gap = 'conflict';
    else if (statuses.has('unavailable')) gap = 'unavailable';
    else if (statuses.has('available')) gap = 'needs-verification';
    return [topic, { procedure, sources, duplicates: matches.length - observations.size, gap }];
  }));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const report = inventory(JSON.parse(readFileSync(0, 'utf8')));
    console.log(JSON.stringify(report, null, 2));
  } catch {
    console.error('Expected an array of inventory observations on stdin.');
    process.exitCode = 1;
  }
}
