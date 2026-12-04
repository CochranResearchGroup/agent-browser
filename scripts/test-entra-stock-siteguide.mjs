import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {decide, start} from '../packages/client/src/stock-siteguide.mjs';

const {cases, origins} = JSON.parse(
  readFileSync(new URL('../config/siteguides/stock/entra-cases.json', import.meta.url)),
);
const guide = start('entra', 'v1');
for (const [state, origin, action] of cases) {
  assert.equal(decide(guide, state, origin, origins), action);
}
