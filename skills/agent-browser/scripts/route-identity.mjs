import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

import {
  nonempty, selectIdentity, validDiscovery, validatePreferences, verifyWorkspace,
} from './route-identity-core.mjs';

function run(args) {
  let request;
  let values;
  try {
    ({ values } = parseArgs({ args, options: {
      help: { type: 'boolean' }, settings: { type: 'string' },
    } }));
    if (values.help) return null;
    request = JSON.parse(readFileSync(0, 'utf8'));
  } catch {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }
  if (!validDiscovery(request?.discovery) ||
      [request.explicit, request.project, request.taskRef].some((value) =>
        value !== undefined && !nonempty(value))) {
    return { status: 'invalid_request', nextAction: 'review_discovery_and_request' };
  }
  const { evidenceScope, application } = request.discovery;
  let preferences;
  try {
    preferences = values.settings === undefined ? {} :
      validatePreferences(JSON.parse(readFileSync(values.settings, 'utf8')), evidenceScope)
        .applications.find((entry) => entry.applicationId === application.id) ?? {};
  } catch {
    return { status: 'invalid_settings', evidenceScope, nextAction: 'review_private_settings' };
  }
  return verifyWorkspace(selectIdentity(request, preferences), request);
}

const result = run(process.argv.slice(2));
if (result === null) {
  console.log('Usage: node route-identity.mjs [--settings <file>] < request.json');
} else {
  console.log(JSON.stringify(result));
  if (['invalid_request', 'invalid_settings'].includes(result.status)) process.exitCode = 2;
}
