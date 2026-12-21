import { readFileSync } from 'node:fs';
import { parseArgs } from 'node:util';

const collections = [
  'families', 'applications', 'capabilities', 'identities', 'methods', 'guides', 'readiness',
];

function readCatalog(path, scope) {
  const catalog = JSON.parse(readFileSync(path, 'utf8'));
  if (catalog?.schemaVersion !== 1 ||
      !['synthetic', 'local'].includes(catalog.scope) ||
      (scope !== undefined && catalog.scope !== scope)) {
    throw new Error('unsupported catalog');
  }
  return catalog;
}

function loadCatalog(base, extensions) {
  const catalog = readCatalog(base);
  const layers = [catalog, ...extensions.map((path) => readCatalog(path, catalog.scope))];
  const merged = { scope: catalog.scope };
  for (const collection of collections) {
    merged[collection] = layers.flatMap((layer) => {
      if (!Object.hasOwn(layer, collection)) return [];
      requireCatalog(Array.isArray(layer[collection]));
      return layer[collection];
    });
  }
  validateCatalog(merged);
  return merged;
}

function requireCatalog(valid) {
  if (!valid) throw new Error('invalid catalog record or reference');
}

function nonempty(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function textList(list, predicate = nonempty) {
  return Array.isArray(list) && list.every(predicate);
}

function uniqueRecords(records) {
  const byId = new Map();
  for (const record of records) {
    requireCatalog(record && typeof record.id === 'string' &&
      /^[a-z0-9][a-z0-9._-]*$/.test(record.id) && nonempty(record.ref) &&
      !byId.has(record.id));
    byId.set(record.id, record);
  }
  return byId;
}

function validLinks(ids, records, predicate = () => true) {
  return textList(ids, (id) => records.has(id) && predicate(records.get(id))) &&
    new Set(ids).size === ids.length;
}

/** Validate links across all layers before returning any discovery result. */
function validateCatalog(catalog) {
  const [families, applications, capabilities, identities, methods, guides] =
    collections.filter((key) => key !== 'readiness').map((key) => uniqueRecords(catalog[key]));
  for (const family of families.values()) requireCatalog(nonempty(family.name));
  for (const application of applications.values()) {
    requireCatalog(nonempty(application.name) && textList(application.aliases) &&
      validLinks(application.familyIds, families) && application.familyIds.length > 0);
  }
  for (const identity of identities.values()) {
    requireCatalog(applications.has(identity.applicationId) && nonempty(identity.label) &&
      (identity.profileRef === undefined || nonempty(identity.profileRef)));
  }
  for (const method of methods.values()) {
    requireCatalog((method.applicationId === undefined || applications.has(method.applicationId)) &&
      ['browser', 'skill', 'asba', 'api', 'mcp'].includes(method.kind) &&
      textList(method.constraints));
  }
  for (const guide of guides.values()) {
    requireCatalog((guide.applicationId === undefined || applications.has(guide.applicationId)) &&
      nonempty(guide.name));
  }
  for (const capability of capabilities.values()) {
    const appliesToApplication = ({ applicationId }) =>
      applicationId === undefined || applicationId === capability.applicationId;
    requireCatalog(applications.has(capability.applicationId) && nonempty(capability.name) &&
      textList(capability.aliases) && textList(capability.constraints) &&
      validLinks(capability.identityIds, identities, appliesToApplication) &&
      validLinks(capability.methodIds, methods, appliesToApplication) &&
      validLinks(capability.guideIds, guides, appliesToApplication));
  }

  const seen = new Set();
  for (const entry of catalog.readiness) {
    requireCatalog(entry);
    const { capabilityId, identityId, methodId, state, ref } = entry;
    const capability = capabilities.get(capabilityId);
    const key = JSON.stringify([capabilityId, identityId, methodId]);
    requireCatalog(capability?.identityIds.includes(identityId) &&
      capability.methodIds.includes(methodId) && nonempty(ref) && !seen.has(key) &&
      ['discovered', 'documented', 'tested', 'qualified', 'degraded', 'blocked', 'retired']
        .includes(state));
    seen.add(key);
  }
}

function words(value) {
  return value.normalize('NFKC').toLowerCase().match(/[\p{L}\p{N}]+/gu)?.join(' ') ?? '';
}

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
