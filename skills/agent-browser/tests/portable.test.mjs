import assert from 'node:assert/strict';
import { copyFileSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';

const skill = new URL('../', import.meta.url);
const portable = fileURLToPath(new URL('scripts/portable-family.mjs', skill));
const definitions = fileURLToPath(new URL('templates/portable-family.synthetic.json', skill));
const fixture = new URL('templates/automation-family.synthetic.json', skill);

function write(path, value) {
  writeFileSync(path, JSON.stringify(value));
  return path;
}

function read(path) {
  return JSON.parse(readFileSync(path, 'utf8'));
}

function workspace(context) {
  const dir = mkdtempSync(join(tmpdir(), 'portable-family-'));
  context.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function run(script, args, { cwd, input, exit = 0 } = {}) {
  const result = spawnSync(process.execPath, [script, ...args], {
    cwd, input, encoding: 'utf8', env: { HOME: cwd, XDG_CONFIG_HOME: cwd, XDG_STATE_HOME: cwd },
  });
  assert.equal(result.status, exit, result.stderr);
  return JSON.parse(result.stdout);
}

function exportFixture(dir) {
  const catalog = read(fixture);
  catalog.scope = 'local';
  catalog.families[0].ref = '/private-origin/family';
  catalog.methods[0].ref = '/private-origin/provider';
  catalog.identities[0].profileRef = '/private-origin/profile';
  catalog.readiness[0].state = 'qualified';
  catalog.readiness[0].ref = '/private-origin/evidence';
  catalog.capabilities[0].credential = 'private-marker';
  catalog.guides[0].resourceId = 'private-marker';
  catalog.resources = [{ id: 'private-marker' }];
  catalog.tasks = [{ id: 'private-marker' }];
  const source = write(join(dir, 'source.json'), catalog);
  const bundle = join(dir, 'bundle.json');
  const exported = run(portable, [
    'export', '--catalog', source, '--family', 'design', '--definitions', definitions, '--output', bundle,
  ], { cwd: dir });
  assert.equal(exported.status, 'exported');
  return { source, bundle, bytes: readFileSync(bundle, 'utf8') };
}

test('an isolated recipient discovers reusable definitions and must bind and qualify independently', (context) => {
  const sender = workspace(context);
  const recipient = workspace(context);
  const { bundle, bytes, source } = exportFixture(sender);
  assert.doesNotMatch(bytes, /private-origin|private-marker|fixture:evidence|fixture:identities|teamwork|qualified/);

  // The recipient receives the bundle and published skill scripts only.
  const received = join(recipient, basename(bundle));
  copyFileSync(bundle, received);
  rmSync(source);
  for (const script of ['portable-family', 'family-catalog', 'discover-family', 'route-identity', 'choose-method']) {
    const name = `${script}.mjs`;
    copyFileSync(new URL(`scripts/${name}`, skill), join(recipient, name));
  }
  const installed = join(recipient, 'installed.json');
  assert.deepEqual(run(join(recipient, 'portable-family.mjs'), [
    'install', '--bundle', received, '--output', installed,
  ], { cwd: recipient }), {
    status: 'installed', familyId: 'design', scope: 'local',
    binding: 'required', qualification: 'required',
  });

  const installedCatalog = read(installed);
  assert.deepEqual(installedCatalog.portableDefinitions.map(({ kind }) => kind), [
    'guide', 'routine', 'playbook', 'qualification', 'integration',
  ]);
  assert.deepEqual(installedCatalog.identities, []);
  assert.deepEqual(installedCatalog.readiness, []);
  const request = ['--', 'Find a design in Poster Studio'];
  const discover = (extra = []) => run(join(recipient, 'discover-family.mjs'), [
    '--catalog', installed, ...extra, ...request,
  ], { cwd: recipient });
  const result = discover();
  assert.equal(result.status, 'matched');
  assert.equal(result.nextAction, 'bind_identity');
  assert.equal(result.guides[0].ref, 'portable:guides/poster-search');
  assert.deepEqual(result.identities, []);
  assert.deepEqual(result.readiness, []);
  assert.equal(run(join(recipient, 'route-identity.mjs'), [], {
    cwd: recipient, input: JSON.stringify({ discovery: result }),
  }).status, 'identity_unavailable');

  // Bind an independently chosen recipient profile in private local catalog data.
  installedCatalog.identities.push({
    id: 'recipient-workspace', applicationId: 'poster-studio', label: 'Recipient workspace',
    profileRef: 'local:recipient-profile', ref: 'local:recipient-workspace',
  });
  installedCatalog.capabilities[0].identityIds = ['recipient-workspace'];
  write(installed, installedCatalog);
  const bound = discover();
  const selected = run(join(recipient, 'route-identity.mjs'), [], {
    cwd: recipient, input: JSON.stringify({ discovery: bound }),
  });
  assert.equal(selected.status, 'selected');
  assert.equal(selected.identity.profileRef, 'local:recipient-profile');
  assert.equal(selected.nextAction, 'observe_workspace');
  const assessment = write(join(recipient, 'assessment.json'), {
    schemaVersion: 1, evidenceScope: 'local', applicationId: 'poster-studio',
    capabilityId: 'find-design', identityId: 'recipient-workspace',
    methods: [{
      methodId: 'poster-browser', ref: 'local:assessment', experiences: [],
      availability: 'available', access: 'allowed', authorization: 'allowed',
      dataBoundary: 'allowed', constraints: 'satisfied',
      scores: { reliability: 5, fidelity: 5, cost: 5, time: 5, recoverability: 5 },
    }],
  });
  const method = run(join(recipient, 'choose-method.mjs'), [
    '--identity-id', 'recipient-workspace', '--assessment', assessment,
  ], { cwd: recipient, input: JSON.stringify(bound) });
  assert.equal(method.status, 'no_eligible_method');
  assert.deepEqual(method.excluded[0].reasons, ['readiness_unverified']);
});

function install(dir, bundle, output, options = []) {
  return run(portable, ['install', '--bundle', bundle, '--output', output, ...options], { cwd: dir, exit: 2 });
}

test('rejects incompatible definitions and state without publishing or running a bundle', (context) => {
  const dir = workspace(context);
  const { bundle } = exportFixture(dir);
  const output = join(dir, 'installed.json');
  const rejected = join(dir, 'rejected.json');
  const changes = [
    (draft) => { draft.schemaVersion = 2; },
    (draft) => { draft.catalog.schemaVersion = 2; },
    (draft) => { draft.catalog.profiles = [{ id: 'private' }]; },
    (draft) => { draft.catalog.identities.push(read(fixture).identities[0]); },
    (draft) => { draft.catalog.capabilities[0].identityIds = ['team']; },
    (draft) => { draft.catalog.capabilities[0].methodIds = ['missing']; },
    (draft) => { draft.catalog.guides[0].ref = '../../local-guide'; },
    (draft) => { draft.definitions[0].source = './arbitrary-handler.mjs'; },
    (draft) => { draft.definitions[0].steps = [{ shell: 'external command' }]; },
    (draft) => { draft.definitions.splice(3, 1); },
  ];
  for (const change of changes) {
    const draft = read(bundle);
    change(draft);
    assert.deepEqual(install(dir, write(rejected, draft), output), {
      status: 'incompatible_or_unreadable',
    });
    assert.equal(existsSync(output), false);
  }
});

test('preserves an existing workflow on catalog, alias, scope and destination conflicts', (context) => {
  const dir = workspace(context);
  const { source, bundle } = exportFixture(dir);
  const oldKnown = readFileSync(source, 'utf8');
  const output = join(dir, 'installed.json');
  for (const base of [
    source,
    write(join(dir, 'different-scope.json'), read(fixture)),
    write(join(dir, 'alias-collision.json'), {
      schemaVersion: 1,
      scope: 'local',
      families: [{ id: 'graphic-design', name: 'Graphic design', ref: 'local:graphic-design' }],
      applications: [{
        id: 'other-poster-studio', name: 'Other Poster Studio', aliases: [],
        familyIds: ['graphic-design'], ref: 'local:other-poster-studio',
      }],
    }),
  ]) {
    assert.deepEqual(install(dir, bundle, output, ['--catalog', base]), {
      status: 'incompatible_or_unreadable',
    });
    assert.equal(existsSync(output), false);
  }
  assert.deepEqual(install(dir, bundle, source), { status: 'destination_exists' });
  assert.equal(readFileSync(source, 'utf8'), oldKnown);
});

test('installs as a discoverable layer alongside a distinct existing family', (context) => {
  const dir = workspace(context);
  const { bundle } = exportFixture(dir);
  const base = write(join(dir, 'recipient-catalog.json'), {
    schemaVersion: 1,
    scope: 'local',
    families: [{ id: 'research', name: 'Research', ref: 'local:research' }],
    applications: [{
      id: 'paper-desk', name: 'Paper Desk', aliases: [], familyIds: ['research'], ref: 'local:desk',
    }],
    capabilities: [{
      id: 'read-paper', applicationId: 'paper-desk', name: 'Read a paper', aliases: [],
      constraints: [], identityIds: [], guideIds: [], methodIds: [], ref: 'local:read-paper',
    }],
  });
  const layer = join(dir, 'new-layer.json');
  const discover = (request, extensions) => run(
    fileURLToPath(new URL('scripts/discover-family.mjs', skill)),
    ['--catalog', base, ...extensions, '--', request], { cwd: dir },
  );
  const original = discover('Read a paper in Paper Desk', []);
  assert.equal(run(portable, [
    'install', '--bundle', bundle, '--catalog', base, '--output', layer,
  ], { cwd: dir }).status, 'installed');
  const extensions = ['--extension', layer];
  assert.deepEqual(discover('Read a paper in Paper Desk', extensions), original);
  assert.equal(discover('Find a design in Poster Studio', extensions).nextAction, 'bind_identity');
});
