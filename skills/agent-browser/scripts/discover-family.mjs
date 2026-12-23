import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

import { loadCatalog, words } from './family-catalog.mjs';

import { discover } from './discover-family-core.mjs';

function run(args) {
  let options;
  try {
    options = parseArgs({
      args,
      options: {
        catalog: { type: 'string' },
        extension: { type: 'string', multiple: true },
        stdin: { type: 'boolean' },
        help: { type: 'boolean' },
      },
      allowPositionals: true,
    });
  } catch {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }

  const { values, positionals } = options;
  if (values.help) return null;
  if (!values.catalog || positionals.length !== (values.stdin ? 0 : 1)) {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }

  const request = values.stdin ? readFileSync(0, 'utf8') : positionals[0];
  if (!words(request)) return { status: 'invalid_request', nextAction: 'refine_request' };

  let catalog;
  try {
    catalog = loadCatalog(values.catalog, values.extension ?? []);
  } catch {
    return { status: 'invalid_catalog', nextAction: 'review_catalog' };
  }
  return discover(catalog, request);
}

const result = run(process.argv.slice(2));
if (result === null) {
  console.log('Usage: node discover-family.mjs --catalog <file> [--extension <file>] (--stdin | -- "<request>")');
} else {
  console.log(JSON.stringify(result));
  if (result.status.startsWith('invalid_')) process.exitCode = 2;
}
