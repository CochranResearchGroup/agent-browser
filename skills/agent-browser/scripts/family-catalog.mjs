import { readFileSync } from 'node:fs';

const collections = [
  'families', 'applications', 'capabilities', 'identities', 'methods', 'guides', 'readiness',
];

function readCatalog(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function validateLayer(catalog, scope) {
  if (catalog?.schemaVersion !== 1 ||
      !['synthetic', 'local'].includes(catalog.scope) ||
      (scope !== undefined && catalog.scope !== scope)) {
    throw new Error('unsupported catalog');
  }
  return catalog;
}

export function loadCatalog(base, extensions) {
  return mergeCatalogLayers([base, ...extensions].map(readCatalog));
}

export function mergeCatalogLayers([catalog, ...extensions]) {
  validateLayer(catalog);
  const layers = [catalog, ...extensions.map((layer) => validateLayer(layer, catalog.scope))];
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

export function words(value) {
  return value.normalize('NFKC').toLowerCase().match(/[\p{L}\p{N}]+/gu)?.join(' ') ?? '';
}
