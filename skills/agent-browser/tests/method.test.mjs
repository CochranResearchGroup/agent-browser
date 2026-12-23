import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const script = (name) => fileURLToPath(new URL(`../scripts/${name}.mjs`, import.meta.url));
const scores = { reliability: 4, fidelity: 4, cost: 4, time: 4, recoverability: 4 };
const methodKinds = ['browser', 'skill', 'asba', 'api', 'mcp'];
const ref = (id) => `fixture:${id}`;

function fixture(context) {
  const dir = mkdtempSync(join(tmpdir(), 'family-method-'));
  context.after(() => rmSync(dir, { recursive: true, force: true }));
  const catalogPath = join(dir, 'catalog.json');
  const assessmentPath = join(dir, 'assessment.json');
  const catalog = {
    schemaVersion: 1,
    scope: 'synthetic',
    families: [{ id: 'design', name: 'Design tools', ref: ref('design') }],
    applications: [{
      id: 'studio', name: 'Fixture Studio', aliases: [], familyIds: ['design'], ref: ref('studio'),
    }],
    capabilities: [{
      id: 'report', applicationId: 'studio', name: 'Read a report', aliases: [],
      identityIds: ['team', 'personal'], methodIds: methodKinds, guideIds: [],
      constraints: ['Verify the workspace.'], ref: ref('report'),
    }],
    identities: ['team', 'personal'].map((id) => ({
      id, applicationId: 'studio', label: 'Shared email', ref: ref(id),
    })),
    methods: methodKinds.map((kind) => ({ id: kind, kind, constraints: [], ref: ref(kind) })),
    readiness: methodKinds.map((methodId) => ({
      capabilityId: 'report', identityId: 'team', methodId, state: 'qualified',
      ref: ref(`readiness/${methodId}`),
    })),
  };
  const assessment = {
    schemaVersion: 1, evidenceScope: 'synthetic', applicationId: 'studio', capabilityId: 'report',
    identityId: 'team', methods: methodKinds.map((methodId) => ({
      methodId,
      experiences: [methodId === 'browser' ? 'browser-subscription' : 'generic'],
      availability: 'available', access: 'allowed', authorization: 'allowed',
      dataBoundary: 'allowed', constraints: 'satisfied', scores: { ...scores },
      ref: ref(`assessment/${methodId}`),
    })),
  };
  function discover() {
    writeFileSync(catalogPath, JSON.stringify(catalog));
    const result = spawnSync(process.execPath, [
      script('discover-family'), '--catalog', catalogPath, '--', 'Read a report in Fixture Studio',
    ], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout);
  }
  function choose({ discovery = discover(), identityId = 'team', exit = 0 } = {}) {
    writeFileSync(assessmentPath, JSON.stringify(assessment));
    const result = spawnSync(process.execPath, [
      script('choose-method'), '--identity-id', identityId, '--assessment', assessmentPath,
    ], { input: JSON.stringify(discovery), encoding: 'utf8' });
    assert.equal(result.status, exit, result.stderr);
    return JSON.parse(result.stdout);
  }
  return { assessment, catalog, choose, discover };
}

test('the browser subscription request excludes higher-ranked alternative experiences', (context) => {
  const { assessment, choose } = fixture(context);
  assessment.requiredExperience = 'browser-subscription';
  assessment.methods.find(({ methodId }) => methodId === 'api').scores.reliability = 5;

  const result = choose();
  assert.equal(result.status, 'selected');
  assert.equal(result.selectedMethodId, 'browser');
  assert.equal(result.evidenceScope, 'synthetic');
  assert.equal(result.nextAction, 'inspect_fixture');
  assert.equal(result.ranked[0].readinessRef, 'fixture:readiness/browser');
  assert.deepEqual(result.excluded.find(({ methodId }) => methodId === 'api').reasons,
    ['experience_mismatch']);
});

test('missing ASBA and connector restrictions cannot win despite higher scores', (context) => {
  const { assessment, choose } = fixture(context);
  for (const route of assessment.methods) route.scores.reliability = 5;
  assessment.methods.find(({ methodId }) => methodId === 'asba').availability = 'unavailable';
  assessment.methods.find(({ methodId }) => methodId === 'mcp').access = 'restricted';
  const api = assessment.methods.find(({ methodId }) => methodId === 'api');
  api.authorization = 'denied';
  api.dataBoundary = 'restricted';
  const browser = assessment.methods.find(({ methodId }) => methodId === 'browser');
  browser.constraints = 'unsatisfied';

  const result = choose();
  assert.equal(result.selectedMethodId, 'skill');
  assert.deepEqual(Object.fromEntries(result.excluded.map(({ methodId, reasons }) =>
    [methodId, reasons])), {
    browser: ['constraints_unsatisfied'],
    asba: ['unavailable'],
    api: ['authorization_denied', 'data_boundary_restricted'],
    mcp: ['access_restricted'],
  });
});

test('eligible alternatives are ranked lexicographically and the deciding criterion is reported', (context) => {
  const { assessment, choose } = fixture(context);
  // The kind with the lowest score in a criterion loses to the other methods
  // even with better scores on every later criterion.
  for (const [index, criterion] of Object.keys(scores).entries()) {
    const route = assessment.methods[index];
    const later = Object.keys(scores).slice(index + 1);
    route.scores[criterion] = 3;
    for (const key of later) route.scores[key] = 5;
  }

  const result = choose();
  assert.deepEqual(result.ranked.map(({ methodId }) => methodId),
    ['mcp', 'api', 'asba', 'skill', 'browser']);
  assert.equal(result.selectedMethodId, 'mcp');
  assert.deepEqual(result.selectionReason, { criterion: 'time', comparedTo: 'api' });
});

test('an explicit method kind stops when that kind is unavailable', (context) => {
  const { assessment, choose } = fixture(context);
  assessment.requiredMethodKind = 'browser';
  assessment.methods.find(({ methodId }) => methodId === 'browser').availability = 'unavailable';
  assessment.methods.find(({ methodId }) => methodId === 'api').scores.reliability = 5;

  const result = choose();
  assert.equal(result.status, 'no_eligible_method');
  assert.equal(result.selectedMethodId, undefined);
  assert.deepEqual(result.excluded.find(({ methodId }) => methodId === 'api').reasons,
    ['explicit_kind_mismatch']);
});

test('a selected workspace cannot borrow readiness or assessment from another identity', (context) => {
  const { assessment, choose } = fixture(context);
  assert.equal(choose({ identityId: 'missing' }).status, 'identity_not_found');
  assert.equal(choose({ identityId: 'personal', exit: 2 }).status, 'invalid_assessment');

  assessment.identityId = 'personal';
  const result = choose({ identityId: 'personal' });
  assert.equal(result.status, 'no_eligible_method');
  assert.equal(result.selectedMethodId, undefined);
  assert.ok(result.excluded.every(({ reasons }) => reasons.includes('readiness_unverified')));
});

test('unresolved discovery and tied scores yield no selected method', (context) => {
  const { choose } = fixture(context);
  assert.equal(choose({ discovery: { status: 'ambiguous_capability' } }).status, 'discovery_unresolved');
  const result = choose();
  assert.equal(result.status, 'ambiguous_method');
  assert.equal(result.selectedMethodId, undefined);
});

test('mis-scoped or duplicate assessments fail closed without echoing input', (context) => {
  const { assessment, choose } = fixture(context);
  assessment.evidenceScope = 'local';
  const failed = { status: 'invalid_assessment', nextAction: 'review_assessment' };
  assert.deepEqual(choose({ exit: 2 }), failed);

  assessment.evidenceScope = 'synthetic';
  assessment.methods.push(assessment.methods[0]);
  assert.deepEqual(choose({ exit: 2 }), failed);
});

test('a local recommendation keeps authority verification pending for the named method', (context) => {
  const { assessment, catalog, choose } = fixture(context);
  catalog.scope = 'local';
  assessment.evidenceScope = 'local';
  assessment.requiredMethodId = 'api';
  assessment.methods = assessment.methods.filter(({ methodId }) => methodId === 'api');

  const result = choose();
  assert.equal(result.selectedMethodId, 'api');
  assert.equal(result.nextAction, 'verify_authorities');
  assert.deepEqual(result.selectionReason, { criterion: 'only_eligible_method' });
  assert.deepEqual(result.excluded.find(({ methodId }) => methodId === 'browser').reasons,
    ['explicit_method_mismatch', 'assessment_missing']);
});
