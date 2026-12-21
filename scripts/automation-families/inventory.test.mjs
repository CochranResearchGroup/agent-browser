import assert from 'node:assert/strict';
import test from 'node:test';
import { inventory } from './inventory.mjs';

test('exports reviewed procedures once and withholds private observations', () => {
  const record = { topic: 'model', source: 'skill', status: 'available', account: 'PRIVATE' };
  const result = inventory([record, record]);
  assert.deepEqual(result.model.sources, ['skill']);
  assert.match(result.model.procedure, /current model/);
  assert.equal(result.model.duplicates, 1);
  assert.equal(JSON.stringify(result).includes('PRIVATE'), false);
});

test('contradictory and unavailable observations remain gaps independent of order', () => {
  const records = [
    { topic: 'model', source: 'skill', status: 'available' },
    { topic: 'model', source: 'skill', status: 'unavailable' },
    { topic: 'completion', source: 'guide', status: 'unavailable' },
    { topic: 'artifact', source: 'PRIVATE', status: 'available' },
  ];
  const result = inventory(records);
  assert.deepEqual(result, inventory(records.toReversed()));
  assert.equal(result.model.gap, 'conflict');
  assert.equal(result.model.duplicates, 0);
  assert.equal(result.completion.gap, 'unavailable');
  assert.equal(result.artifact.gap, 'unobserved');
  assert.equal(JSON.stringify(result).includes('PRIVATE'), false);
});

test('historical procedures alone never establish readiness for a live route', () => {
  const result = inventory([{ topic: 'recovery', source: 'historical', status: 'available' }]);
  assert.equal(result.recovery.gap, 'needs-verification');
  assert.equal(result.compatibility.gap, 'unobserved');
  assert.equal(result.failure.gap, 'unobserved');
  assert.throws(() => inventory({}), TypeError);
});
