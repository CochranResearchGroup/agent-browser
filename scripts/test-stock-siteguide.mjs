import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {start, decide} from '../packages/client/src/stock-siteguide.mjs';
const pin = start('conformance');
const cases = JSON.parse(readFileSync(new URL('../config/siteguides/stock/conformance-cases.json', import.meta.url)));
for (const [state, origin, action] of cases) {
  assert.equal(decide(pin, state, origin, {application:['https://fixture.invalid']}), action);
}

for (const provider of ['google', 'entra']) {
  const fixture = new URL('../config/siteguides/stock/' + provider + '-cases.json', import.meta.url);
  const {cases, origins} = JSON.parse(readFileSync(fixture));
  const pin = start(provider);
  for (const [state, origin, action] of cases) {
    assert.equal(decide(pin, state, origin, origins), action);
  }
}
