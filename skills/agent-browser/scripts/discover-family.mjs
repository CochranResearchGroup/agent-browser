import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

import { loadCatalog, words } from './family-catalog.mjs';

function matches(record, request) {
  return [record.name, ...record.aliases].map(words)
    .some((alias) => alias.length > 0 && request.includes(` ${alias} `));
}

function link({ id, name, ref }) {
  return { id, name, ref };
}

function nextAction(scope, identities, methods) {
  if (scope === 'synthetic') return 'inspect_fixture';
  if (identities.length === 0) return 'bind_identity';
  if (identities.length > 1) return 'resolve_identity';
  if (methods.length === 0) return 'find_method';
  return 'inspect_authorities';
}

/** Read local routing metadata and leave authority and execution with its owners. */
function discover(catalog, request) {
  const evidenceScope = catalog.scope;
  const phrase = ` ${words(request)} `;
  const applications = catalog.applications.filter((record) => matches(record, phrase));
  const [application] = applications;
  if (!application) return { status: 'no_match', evidenceScope, nextAction: 'name_application' };
  if (applications.length > 1) {
    return {
      status: 'ambiguous_application',
      evidenceScope,
      applications: applications.map(link),
      nextAction: 'clarify_application',
    };
  }
  const capabilities = catalog.capabilities.filter((record) =>
    record.applicationId === application.id && matches(record, phrase));
  const [capability] = capabilities;
  if (!capability) {
    return {
      status: 'no_match',
      evidenceScope,
      application: link(application),
      nextAction: 'refine_capability',
    };
  }
  if (capabilities.length > 1) {
    return {
      status: 'ambiguous_capability',
      evidenceScope,
      application: link(application),
      capabilities: capabilities.map(link),
      nextAction: 'clarify_capability',
    };
  }

  const identities = catalog.identities.filter(({ id }) => capability.identityIds.includes(id))
    .map(({ id, label, profileRef, ref }) => ({ id, label, profileRef, ref }));
  const methods = catalog.methods.filter(({ id }) => capability.methodIds.includes(id))
    .map(({ id, kind, constraints, ref }) => ({ id, kind, constraints, ref }));
  return {
    status: 'matched',
    evidenceScope,
    application: link(application),
    capability: link(capability),
    families: catalog.families.filter(({ id }) => application.familyIds.includes(id)).map(link),
    identities,
    methods,
    constraints: capability.constraints,
    guides: catalog.guides.filter(({ id }) => capability.guideIds.includes(id)).map(link),
    readiness: catalog.readiness.filter(({ capabilityId }) => capabilityId === capability.id)
      .map(({ identityId, methodId, state, ref }) => ({ identityId, methodId, state, ref })),
    nextAction: nextAction(evidenceScope, identities, methods),
  };
}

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
