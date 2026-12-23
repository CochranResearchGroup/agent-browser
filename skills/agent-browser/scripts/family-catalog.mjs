import { readFileSync } from 'node:fs';

import { mergeCatalogLayers } from './family-catalog-core.mjs';
export { mergeCatalogLayers, words } from './family-catalog-core.mjs';

function readCatalog(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

export function loadCatalog(base, extensions) {
  return mergeCatalogLayers([base, ...extensions].map(readCatalog));
}
