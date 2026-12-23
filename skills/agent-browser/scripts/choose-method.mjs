import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

import { choose, nonempty, validAssessment, validDiscovery } from './choose-method-core.mjs';

function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function run(args) {
  let options;
  try {
    options = parseArgs({
      args,
      options: {
        'identity-id': { type: 'string' },
        assessment: { type: 'string' },
        help: { type: 'boolean' },
      },
    }).values;
  } catch {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }
  if (options.help) return null;
  const identityId = options['identity-id'];
  if (!nonempty(identityId) || !nonempty(options.assessment)) {
    return { status: 'invalid_request', nextAction: 'read_help' };
  }

  let discovery;
  try {
    discovery = readJson(0);
    if (!nonempty(discovery?.status)) throw new Error('missing discovery status');
    if (discovery.status !== 'matched') {
      return { status: 'discovery_unresolved', nextAction: 'resolve_discovery' };
    }
    if (!validDiscovery(discovery, identityId)) throw new Error('invalid match');
  } catch {
    return { status: 'invalid_discovery', nextAction: 'review_discovery' };
  }
  if (!discovery.identities.some(({ id }) => id === identityId)) {
    return { status: 'identity_not_found', nextAction: 'resolve_identity' };
  }

  let assessment;
  try {
    assessment = readJson(options.assessment);
    if (!validAssessment(assessment, discovery, identityId)) throw new Error('invalid assessment');
  } catch {
    return { status: 'invalid_assessment', nextAction: 'review_assessment' };
  }
  return choose(discovery, identityId, assessment);
}

const result = run(process.argv.slice(2));
if (result === null) {
  console.log('Usage: node discover-family.mjs ... | node choose-method.mjs --identity-id <id> --assessment <file>');
} else {
  console.log(JSON.stringify(result));
  if (result.status.startsWith('invalid_')) process.exitCode = 2;
}
