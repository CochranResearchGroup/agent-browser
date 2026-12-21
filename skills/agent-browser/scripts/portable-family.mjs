import { linkSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { isDeepStrictEqual, parseArgs } from 'node:util';
import { loadCatalog, mergeCatalogLayers, words } from './family-catalog.mjs';

const recordFields = {
  families: ['id', 'name'],
  applications: ['id', 'name', 'aliases', 'familyIds'],
  capabilities: ['id', 'applicationId', 'name', 'aliases', 'identityIds', 'methodIds', 'guideIds', 'constraints'],
  methods: ['id', 'applicationId', 'kind', 'constraints'],
  guides: ['id', 'applicationId', 'name'],
};

const definitionTargets = new Map([
  ['guide', 'guides'],
  ['routine', 'capabilities'],
  ['playbook', 'capabilities'],
  ['qualification', 'capabilities'],
  ['integration', 'methods'],
]);

function requireCompatible(valid) {
  if (!valid) throw new Error('incompatible family definition');
}

function readJson(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function projectRecord(collection, record) {
  const fields = recordFields[collection].filter((field) => Object.hasOwn(record, field));
  return {
    ...Object.fromEntries(fields.map((field) => [field, record[field]])),
    ref: `portable:${collection}/${record.id}`,
  };
}

/** Project one family and only the methods and guides it references. */
function selectFamily(catalog, familyId) {
  const families = catalog.families.filter(({ id }) => id === familyId);
  requireCompatible(families.length === 1);
  const applications = catalog.applications.filter(({ familyIds }) => familyIds.includes(familyId))
    .map((application) => ({ ...application, familyIds: [familyId] }));
  const applicationIds = new Set(applications.map(({ id }) => id));
  const capabilities = catalog.capabilities.filter(({ applicationId }) => applicationIds.has(applicationId))
    .map((capability) => ({ ...capability, identityIds: [] }));
  requireCompatible(capabilities.length > 0);
  const methodIds = new Set(capabilities.flatMap((capability) => capability.methodIds));
  const guideIds = new Set(capabilities.flatMap((capability) => capability.guideIds));
  const records = {
    families, applications, capabilities,
    methods: catalog.methods.filter(({ id }) => methodIds.has(id)),
    guides: catalog.guides.filter(({ id }) => guideIds.has(id)),
  };
  const projected = Object.fromEntries(Object.entries(records).map(([collection, list]) => [
    collection, list.map((record) => projectRecord(collection, record)),
  ]));
  return { schemaVersion: 1, scope: catalog.scope, ...projected, identities: [], readiness: [] };
}

function validateDefinitions(definitions, catalog) {
  requireCompatible(Array.isArray(definitions));
  const ids = new Set();
  const covered = new Set();
  for (const definition of definitions) {
    const { id, kind, targetId, steps } = definition;
    const targetCollection = definitionTargets.get(kind);
    requireCompatible(isDeepStrictEqual(definition, { id, kind, targetId, steps }) &&
      typeof id === 'string' && /^[a-z0-9][a-z0-9._-]*$/.test(id) && !ids.has(id) &&
      targetCollection && catalog[targetCollection].some((record) => record.id === targetId) &&
      Array.isArray(steps) && steps.length > 0 &&
      steps.every((step) => typeof step === 'string' && step.trim().length > 0));
    ids.add(id);
    covered.add(`${kind}:${targetId}`);
  }
  for (const [kind, collection] of [
    ['guide', 'guides'], ['qualification', 'capabilities'], ['integration', 'methods'],
  ]) {
    requireCompatible(catalog[collection].every(({ id }) => covered.has(`${kind}:${id}`)));
  }
}

function validateBundle(bundle) {
  const { schemaVersion, familyId, catalog, definitions } = bundle;
  requireCompatible(schemaVersion === 1 &&
    isDeepStrictEqual(bundle, { schemaVersion, familyId, catalog, definitions }));
  const merged = mergeCatalogLayers([catalog]);
  requireCompatible(isDeepStrictEqual(catalog, selectFamily(merged, familyId)));
  validateDefinitions(definitions, catalog);
}

function validateDestination(existingLayers, incoming) {
  const merged = mergeCatalogLayers([...existingLayers, incoming]);
  const incomingIds = new Set(incoming.applications.map(({ id }) => id));
  const names = (applications) => applications.flatMap(({ name, aliases }) =>
    [name, ...aliases].map(words).filter(Boolean).map((phrase) => ` ${phrase} `));
  const existingNames = names(merged.applications.filter(({ id }) => !incomingIds.has(id)));
  for (const name of names(incoming.applications)) {
    requireCompatible(!existingNames.some((existing) => existing.includes(name) || name.includes(existing)));
  }
}

/** Publish complete data exclusively, preserving an existing destination on collision. */
function publish(path, value) {
  const stage = mkdtempSync(join(dirname(path), '.portable-family-'));
  try {
    const staged = join(stage, 'definition.json');
    writeFileSync(staged, JSON.stringify(value, null, 2) + '\n', { mode: 0o600 });
    linkSync(staged, path);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}

function run(args) {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: {
      help: { type: 'boolean' },
      catalog: { type: 'string' },
      extension: { type: 'string', multiple: true },
      family: { type: 'string' },
      definitions: { type: 'string' },
      bundle: { type: 'string' },
      output: { type: 'string' },
    },
  });
  if (values.help) return null;
  const [operation] = positionals;
  const { catalog, extension = [], family, definitions, bundle, output } = values;
  requireCompatible(positionals.length === 1 && output && (catalog || extension.length === 0));
  if (operation === 'export') {
    requireCompatible(catalog && family && definitions && bundle === undefined);
    const reusableCatalog = selectFamily(loadCatalog(catalog, extension), family);
    const result = { schemaVersion: 1, familyId: family, catalog: reusableCatalog, definitions: readJson(definitions) };
    validateBundle(result);
    publish(output, result);
    return { status: 'exported', familyId: family, scope: reusableCatalog.scope };
  }
  requireCompatible(operation === 'install' && bundle && family === undefined && definitions === undefined);
  const received = readJson(bundle);
  validateBundle(received);
  const layer = { ...received.catalog, portableDefinitions: received.definitions };
  if (catalog) validateDestination([catalog, ...extension].map(readJson), layer);

  publish(output, layer);
  return {
    status: 'installed', familyId: received.familyId, scope: layer.scope,
    binding: 'required', qualification: 'required',
  };
}

try {
  const result = run(process.argv.slice(2));
  if (result === null) {
    console.log([
      'Usage: node portable-family.mjs export --catalog <file> [--extension <file>] --family <id> --definitions <file> --output <new-bundle>',
      '       node portable-family.mjs install --bundle <file> [--catalog <file> [--extension <file>]] --output <new-catalog>',
    ].join('\n'));
  } else {
    console.log(JSON.stringify(result));
  }
} catch (error) {
  const status = error.code === 'EEXIST' ? 'destination_exists' : 'incompatible_or_unreadable';
  console.log(JSON.stringify({ status }));
  process.exitCode = 2;
}
