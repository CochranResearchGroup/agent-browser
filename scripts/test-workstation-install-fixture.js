#!/usr/bin/env node

import assert from 'node:assert/strict';
import {
  appendFileSync,
  chmodSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readlinkSync,
  readdirSync,
  rmSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs';
import { createHash, randomUUID } from 'node:crypto';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';

const repoRoot = resolve(import.meta.dirname, '..');
const fixtureRoot = mkdtempSync(join(tmpdir(), 'agent-browser-workstation-install-'));
const fakeBin = join(fixtureRoot, 'bin');
const commandLog = join(fixtureRoot, 'commands.jsonl');
const installRoot = join(fixtureRoot, 'workstation');
const failedInstallRoot = join(fixtureRoot, 'failed-workstation');
const lockedInstallRoot = join(fixtureRoot, 'locked-workstation');
const drainBlockedRoot = join(fixtureRoot, 'drain-blocked-workstation');
const home = join(fixtureRoot, 'home');
const xdgRoot = join(fixtureRoot, 'xdg');
const agentBrowser = resolveAgentBrowser();
const fixtureRunId = process.env.AGENT_BROWSER_FIXTURE_RUN_ID || randomUUID();
const fixtureEnv = Object.fromEntries(
  Object.entries(process.env).filter(([key]) => !key.startsWith('AGENT_BROWSER_')),
);
fixtureEnv.AGENT_BROWSER_FIXTURE_RUN_ID = fixtureRunId;
fixtureEnv.AGENT_BROWSER_FIXTURE_BIN = agentBrowser;
const fixtureBinarySha256 = sha256(agentBrowser);
const mcpClients = [];

const expectedUnits = new Set([
  'agent-browser-dashboard-backend.service',
  'agent-browser-dashboard.service',
  'agent-browser-runtime-interlock.service',
  'agent-browser-runtime-interlock.timer',
  'agent-browser-guacamole-postgres-backup.service',
  'agent-browser-guacamole-postgres-backup.timer',
]);

mkdirSync(fakeBin, { recursive: true });
mkdirSync(home, { recursive: true });
writeFileSync(commandLog, '');
installCommandShim('systemctl');
installCommandShim('sudo');

try {
  assertWorkstationInterface();
  assert.ok(!existsSync(join(home, '.agent-browser/service/state.json')),
    'help must not initialize Service State');
  const beforeLive = liveStateManifest();
  const live = runInstaller(installRoot, ['live', '--json']);
  assert.equal(live.status, 0, live.stderr);
  const observation = assertJsonSuccess(live.stdout, 'live observation');
  assert.equal(observation.advisory, true);
  assert.equal(observation.operatorControlsUpgrade, true);
  assert.equal(typeof observation.complete, 'boolean');
  assert.deepEqual(liveStateManifest(), beforeLive,
    'live-work observation must not mutate persisted runtime state or launch a browser');
  const pendingState = join(home, '.agent-browser/service/state.json.transaction.json');
  mkdirSync(dirname(pendingState), { recursive: true });
  writeFileSync(pendingState, 'retained pending transaction');
  const beforePending = liveStateManifest();
  const pendingObservation = runInstaller(installRoot, ['live', '--json']);
  assert.equal(pendingObservation.status, 0, pendingObservation.stderr);
  const unavailable = assertJsonSuccess(pendingObservation.stdout, 'pending state observation');
  assert.equal(unavailable.available, false);
  assert.equal(unavailable.runtimes, null);
  assert.match(unavailable.warnings[0].message, /runtime_observation_pending_service_state_transaction/);
  assert.deepEqual(liveStateManifest(), beforePending,
    'observation must leave pending state recovery to an explicit request');
  rmSync(pendingState);
  const beforeDryRun = treeManifest(fixtureRoot, ignoredFixturePaths());
  const dryRun = runInstaller(installRoot, ['--dry-run', '--json']);
  assert.equal(
    dryRun.status,
    0,
    `workstation install dry-run must succeed:\n${dryRun.stdout}${dryRun.stderr}`,
  );
  const dryRunPayload = assertJsonSuccess(dryRun.stdout, 'dry-run');
  assert.equal(
    dryRunPayload.serviceStateMigrationPreview.schemaVersion,
    'agent-browser.service-state-migration-preview.v1',
    'dry-run must expose the source-free Service State migration preview',
  );
  assert.equal(
    dryRunPayload.serviceStateMigrationPreview.mutation,
    false,
    'migration preview must remain read-only',
  );
  assert.equal(
    dryRunPayload.serviceStateMigrationPreview.backupCreated,
    false,
    'migration preview must not create a backup',
  );
  assert.deepEqual(
    dryRunPayload.serviceStateMigrationPreview.summary.protectedRecordRemovals,
    [],
    'default migration must not remove protected records',
  );
  assert.deepEqual(
    treeManifest(fixtureRoot, ignoredFixturePaths()),
    beforeDryRun,
    'dry-run must not mutate HOME, XDG paths, or the workstation install root',
  );
  assert.equal(
    readFileSync(commandLog, 'utf8'),
    '',
    'dry-run must not invoke systemctl or sudo',
  );

  const firstApply = runInstaller(installRoot, ['--apply', '--json']);
  assert.equal(
    firstApply.status,
    0,
    `workstation install apply must succeed:\n${firstApply.stdout}${firstApply.stderr}`,
  );
  const firstApplyPayload = assertJsonSuccess(firstApply.stdout, 'first apply');
  const originalReceipt = readFileSync(firstApplyPayload.runtimeCensusTransaction);
  assert.ok(existsSync(installRoot), 'apply must create the isolated workstation root');

  const generationStore = join(
    installRoot,
    '.local',
    'lib',
    'agent-browser',
    'generations',
  );
  const currentSelector = join(
    installRoot,
    '.local',
    'lib',
    'agent-browser',
    'current',
  );
  const stableBinary = join(installRoot, '.local', 'bin', 'agent-browser');
  const transactionStore = join(
    installRoot,
    '.agent-browser',
    'runtime-adoption',
    'transactions',
  );
  const transactionArtifactStore = join(
    installRoot,
    '.agent-browser',
    'runtime-adoption',
    'transaction-artifacts',
  );
  const transactionLedgerPaths = new Set([
    transactionStore,
    transactionArtifactStore,
  ]);
  assert.equal(
    lstatSync(currentSelector).isSymbolicLink(),
    true,
    'apply must atomically select one immutable runtime generation',
  );
  assert.equal(
    lstatSync(stableBinary).isSymbolicLink(),
    true,
    'the stable command must resolve through the current-generation selector',
  );
  const generationIds = readdirSync(generationStore);
  assert.equal(generationIds.length, 1, 'first apply must create exactly one generation');
  const selectedGenerationRoot = join(generationStore, generationIds[0]);
  for (const relative of [
    join('bin', 'agent-browser'),
    join('support', 'manifest.json'),
    join('units', 'agent-browser-dashboard-backend.service'),
    join('units', 'agent-browser-dashboard.service'),
    'generation.json',
  ]) {
    assert.ok(
      existsSync(join(selectedGenerationRoot, relative)),
      `selected generation must contain ${relative}`,
    );
  }
  const selectedGenerationManifest = JSON.parse(
    readFileSync(join(selectedGenerationRoot, 'generation.json'), 'utf8'),
  );
  assert.equal(selectedGenerationManifest.environment, 'production');
  assert.deepEqual(selectedGenerationManifest.desktopInputProvider, {
    enabled: true,
    providerId: 'controlled-x11-xtest',
    capability: 'guarded_pointer_keyboard_v1',
    recipeId: 'p131-controlled-x11-v1',
    recipeIds: ['p131-controlled-x11-v1', 'cloudflare-turnstile-v1', 'hcaptcha-checkbox-v1'],
  });
  for (const entry of treeManifest(selectedGenerationRoot)) {
    assert.equal(
      entry.mode & 0o222,
      0,
      `immutable generation entry must not be writable: ${entry.path}`,
    );
  }

  assert.equal(readdirSync(transactionStore).length, 1, 'first apply must write one transaction');
  assertTransactionTerminal(transactionStore, 'accepted');
  const transactionStatus = runInstaller(installRoot, ['status', '--json']);
  assert.equal(transactionStatus.status, 0, transactionStatus.stderr);
  const transactionStatusPayload = JSON.parse(transactionStatus.stdout);
  assert.equal(
    transactionStatusPayload.latestTransaction.state,
    'accepted',
  );
  assert.equal(Object.hasOwn(transactionStatusPayload, 'admissionDraining'), false,
    'upgrade status must not expose an admission marker as authority');
  assert.equal(transactionStatusPayload.selectedGenerationId, generationIds[0]);
  assert.deepEqual(transactionStatusPayload.readiness, {
    payloadReady: true,
    selectedGenerationReady: true,
    currentSelectionEvidence: null,
    runtimeConvergenceReady: true,
    upgradeTransactionState: 'accepted',
    dashboardIngressReady: false,
    operatorJourneyReady: false,
    rollbackReady: true,
    ready: false,
  });
  assert.equal(
    transactionStatusPayload.ready,
    false,
    'an isolated payload fixture must not claim installed operator-journey acceptance',
  );
  assert.doesNotMatch(
    transactionStatus.stdout,
    /profileIdentityDigest|cdpEndpoint|immutableInstallationPath|transactionPath/,
    'public transaction status must omit private runtime and filesystem evidence',
  );
  const firstManifest = treeManifest(installRoot, transactionLedgerPaths);
  const firstMigrationArtifacts = readdirSync(transactionArtifactStore);
  assert.equal(
    firstMigrationArtifacts.length,
    3,
    'first apply must retain the original, migrated, and receipted Service State artifacts',
  );
  assertMigrationArtifactRoles(firstMigrationArtifacts, 1);
  const installedLinks = firstManifest.filter((entry) => entry.type === 'symlink');
  assert.ok(installedLinks.length > 0, 'immutable generation selection must use stable links');
  for (const entry of installedLinks) {
    const linkPath = join(installRoot, entry.path);
    const target = readlinkSync(linkPath);
    assert.equal(
      target.startsWith('/'),
      false,
      `${entry.path} must not use an absolute link target`,
    );
    assert.ok(
      resolve(dirname(linkPath), target).startsWith(`${installRoot}/`),
      `${entry.path} must resolve only inside the installed workstation root`,
    );
  }
  const installedFiles = regularFiles(installRoot);
  const installedBinary = stableBinary;
  assert.ok(existsSync(installedBinary), 'apply must install the agent-browser executable');
  assert.notEqual(
    statSync(installedBinary).mode & 0o111,
    0,
    'the installed agent-browser payload must be executable',
  );
  assert.equal(existsSync(join(installRoot, '.agent-browser/runtime-adoption/admission-drain.json')), false,
    'installation must not create an upgrade marker');
  const admissionRoot = join(home, '.agent-browser', 'runtime-adoption');
  mkdirSync(admissionRoot, { recursive: true });
  writeFileSync(
    join(admissionRoot, 'admission-drain.json'),
    JSON.stringify({
      schemaVersion: 'agent-browser.runtime-adoption.v1',
      transactionId: 'upgrade-fixture',
      candidateGenerationId: 'candidate-fixture',
      transactionRevision: 7,
      recordedAt: '2026-09-14T00:00:00Z',
    }),
  );
  const admissionEnv = {
    ...fixtureEnv,
    HOME: home,
    XDG_RUNTIME_DIR: xdgRoot,
    AGENT_BROWSER_RUNTIME_HOST: '1',
    AGENT_BROWSER_RUNTIME_ADMISSION_TRANSACTION_ID: 'upgrade-fixture',
    AGENT_BROWSER_RUNTIME_ADMISSION_TRANSACTION_REVISION: '7',
  };
  const legacyRouteProfile = 'rdp-guac-route-b-viewer';
  const legacyRouteBrowser = `session:${legacyRouteProfile}`;
  const legacyRouteUserData = join(home, 'legacy-generation-route-profile');
  const currentRouteUserData = join(
    home,
    '.agent-browser',
    'runtime-profiles',
    legacyRouteProfile,
    'user-data',
  );
  mkdirSync(legacyRouteUserData, { recursive: true });
  mkdirSync(currentRouteUserData, { recursive: true });
  const profileIdentityDigest = (path) => createHash('sha256')
    .update(`agent-browser.profile-identity.v1\n${resolve(path)}`)
    .digest('hex');
  const legacyRouteProfileDigest = profileIdentityDigest(legacyRouteUserData);
  const serviceStateDir = join(home, '.agent-browser', 'service');
  mkdirSync(serviceStateDir, { recursive: true });
  writeFileSync(
    join(serviceStateDir, 'state.json'),
    JSON.stringify({
      profiles: {
        [legacyRouteProfile]: {
          id: legacyRouteProfile,
          name: legacyRouteProfile,
          userDataDir: legacyRouteUserData,
          persistent: true,
        },
      },
      runtimeOwnerRegistry: {
        revision: 1,
        owners: {
          [legacyRouteProfileDigest]: {
            ownerId: 'legacy-route-owner',
            profileIdentityDigest: legacyRouteProfileDigest,
            state: 'ready',
            ownerGeneration: 1,
            browserId: legacyRouteBrowser,
            daemonSessionRoute: legacyRouteProfile,
            processInstanceDigest: '1'.repeat(64),
            browserFamily: 'chrome',
            cdpEndpointIdentityDigest: '2'.repeat(64),
            targetSetDigest: '3'.repeat(64),
          },
        },
        lifecycleRecords: {
          [legacyRouteBrowser]: {
            logicalBrowserId: legacyRouteBrowser,
            profileIdentityDigest: legacyRouteProfileDigest,
            ownerGeneration: 1,
            lifecycleState: 'terminal',
            cleanupObligationState: 'satisfied',
            terminalEvidence: ['exact_process_exited', 'profile_lock_released'],
          },
        },
      },
    }),
  );
  const routeAdmissionSocket = join(xdgRoot, 'route-admission-socket');
  const routeViewerAdmission = spawnSync(
    installedBinary,
    [
      '--json',
      '--session',
      legacyRouteProfile,
      '--runtime-profile',
      legacyRouteProfile,
      '--executable-path',
      '/bin/false',
      'open',
      'about:blank',
    ],
    {
      encoding: 'utf8',
      env: {
        ...admissionEnv,
        AGENT_BROWSER_SOCKET_DIR: routeAdmissionSocket,
      },
    },
  );
  assert.notEqual(routeViewerAdmission.status, 0);
  assert.doesNotMatch(
    JSON.parse(routeViewerAdmission.stdout).error,
    /runtime_admission_draining/,
    'the exact transaction claim must pass canonical route-viewer launch admission',
  );
  assert.doesNotMatch(
    JSON.parse(routeViewerAdmission.stdout).error,
    /existing_session_profile_identity_(?:unproven|inconsistent|ambiguous)/,
    'terminal legacy route-owner history must not block the stable runtime-profile launch',
  );
  const routeHeaderAdmission = spawnSync(
    installedBinary,
    [
      '--json',
      '--session',
      'rdp-guac-route-a-viewer',
      '--runtime-profile',
      'rdp-guac-route-a-viewer',
      '--executable-path',
      '/bin/false',
      'set',
      'headers',
      '{}',
    ],
    {
      encoding: 'utf8',
      env: {
        ...admissionEnv,
        AGENT_BROWSER_SOCKET_DIR: routeAdmissionSocket,
      },
    },
  );
  assert.notEqual(routeHeaderAdmission.status, 0);
  assert.doesNotMatch(
    JSON.parse(routeHeaderAdmission.stdout).error,
    /runtime_admission_draining/,
    'secondary route-viewer commands must retain exact claimed launch admission',
  );
  const ordinaryProfilePath = join(fixtureRoot, 'ordinary-profile-user-data');
  mkdirSync(ordinaryProfilePath, { recursive: true });
  const ordinaryProfileAdmission = spawnSync(
    installedBinary,
    [
      '--json',
      '--session',
      'ordinary-profile',
      '--runtime-profile',
      'fixture-ordinary',
      '--profile',
      ordinaryProfilePath,
      '--executable-path',
      '/bin/false',
      'open',
      'about:blank',
    ],
    {
      encoding: 'utf8',
      env: {
        ...admissionEnv,
        AGENT_BROWSER_SOCKET_DIR: join(xdgRoot, 'ordinary-admission-socket'),
      },
    },
  );
  assert.notEqual(
    ordinaryProfileAdmission.status,
    0,
    'the deliberately invalid executable must still fail',
  );
  assert.doesNotMatch(
    JSON.parse(ordinaryProfileAdmission.stdout).error,
    /runtime_admission_drain/,
    'legacy installer metadata must not block ordinary managed profiles',
  );
  for (const unit of expectedUnits) {
    const unitPath = join(installRoot, '.config', 'systemd', 'user', unit);
    assert.ok(existsSync(unitPath), `apply must install ${unit}`);
    assert.equal(
      lstatSync(unitPath).isSymbolicLink(),
      true,
      `${unit} must resolve through the current-generation selector`,
    );
  }
  const dashboardUnit = join(
    installRoot,
    '.config',
    'systemd',
    'user',
    'agent-browser-dashboard.service',
  );
  const dashboardSource = readFileSync(dashboardUnit, 'utf8');
  assert.match(
    dashboardSource,
    /EnvironmentFile=-%h\/.agent-browser\/\.env/,
    'dashboard service must load the managed agent-browser environment',
  );
  assert.match(
    dashboardSource,
    /AGENT_BROWSER_DASHBOARD_INGRESS=1/,
    'dashboard service must remain the stable ingress process',
  );
  const dashboardBackendSource = readFileSync(
    join(installRoot, '.config', 'systemd', 'user', 'agent-browser-dashboard-backend.service'),
    'utf8',
  );
  assert.match(
    dashboardBackendSource,
    /AGENT_BROWSER_DASHBOARD=1/,
    'dashboard backend service must run the generation-specific application server',
  );
  assert.match(
    dashboardBackendSource,
    /AGENT_BROWSER_DASHBOARD_BACKEND_ONLY=1/,
    'dashboard backend must not race stable ingress for the shared service relay',
  );
  const payloadManifestPath = installedFiles.find(
    (path) => basename(path) === 'manifest.json' && !path.includes(`${join('guacamole')}/`),
  );
  const payloadRoot = dirname(payloadManifestPath);
  const payloadManifest = JSON.parse(readFileSync(payloadManifestPath, 'utf8'));
  assert.equal(
    sha256(installedBinary),
    payloadManifest.binary.sha256,
    'payload manifest must bind the installed binary hash',
  );
  for (const file of payloadManifest.controllerAssets.files) {
    const path = join(payloadRoot, file.path);
    assert.equal(sha256(path), file.sha256, `controller asset hash mismatch: ${file.path}`);
  }
  const guacamoleRoot = join(payloadRoot, 'guacamole');
  assert.equal(
    sha256(join(guacamoleRoot, 'manifest.json')),
    payloadManifest.guacamoleBundleManifestSha256,
    'payload manifest must bind the Guacamole manifest hash',
  );
  for (const file of payloadManifest.guacamoleBundle.files) {
    assert.equal(
      sha256(join(guacamoleRoot, file.path)),
      file.sha256,
      `Guacamole asset hash mismatch: ${file.path}`,
    );
  }

  const payloadFiles = installedFiles.filter((path) => (
    path.includes(`${join('lib', 'agent-browser')}/`)
    && !expectedUnits.has(basename(path))
  ));
  assert.ok(
    payloadFiles.length > 0,
    'apply must install at least one immutable runtime payload under lib/agent-browser',
  );

  const textArtifacts = installedFiles.filter((path) => (
    expectedUnits.has(basename(path))
    || /\.(?:json|service|sh|timer|txt|yaml|yml)$/.test(path)
  ));
  for (const path of textArtifacts) {
    const source = readFileSync(path, 'utf8');
    assert.equal(
      source.includes(repoRoot),
      false,
      `${path} must not reference the source checkout`,
    );
    assert.equal(
      /\bpnpm\b/i.test(source),
      false,
      `${path} must not require pnpm`,
    );
  }

  const interlockUnit = join(
    installRoot,
    '.config',
    'systemd',
    'user',
    'agent-browser-runtime-interlock.service',
  );
  const interlockSource = readFileSync(interlockUnit, 'utf8');
  assert.match(
    interlockSource,
    /ExecStart=.+/,
    'the installed interlock unit must declare an executable payload',
  );
  assert.equal(
    /WorkingDirectory=/.test(interlockSource),
    false,
    'the installed interlock unit must not depend on a mutable working directory',
  );
  for (const path of installedFiles.filter((candidate) => candidate.endsWith('.service'))) {
    const unitSource = readFileSync(path, 'utf8');
    const execStart = unitSource.match(/^ExecStart=(.+)$/m)?.[1];
    assert.ok(execStart, `${path} must declare ExecStart`);
    assert.ok(
      execStart.startsWith(installRoot),
      `${path} must execute only the isolated installed payload`,
    );
  }

  const routeOpener = installedFiles.find(
    (path) => basename(path) === 'open-rdp-guac-route-displays.js',
  );
  const routeOpenerSource = readFileSync(routeOpener, 'utf8');
  assert.equal(
    routeOpenerSource.includes('${args.join'),
    false,
    'route-opener failures must not echo reversible authentication arguments',
  );
  assert.match(
    routeOpenerSource,
    /'open',\s*url,\s*'--headers'/,
    'Guacamole route sessions must apply scoped header authentication on first navigation',
  );
  assert.equal(
    /'open',\s*'about:blank'|'set',\s*'headers'/.test(routeOpenerSource),
    false,
    'Guacamole route sessions must not require an unbound second navigation',
  );
  assert.match(
    routeOpenerSource,
    /'--runtime-profile',\s*profile/,
    'canonical route viewers must use stable managed runtime-profile identity',
  );
  assert.equal(
    /'--profile',\s*profile/.test(routeOpenerSource),
    false,
    'canonical route viewer names must not be interpreted as generation-relative custom paths',
  );
  assert.equal(
    /'eval'|--base64|--stdin/.test(routeOpenerSource),
    false,
    'Guacamole authentication must not inject tokens through eval arguments or input',
  );
  assert.match(
    routeOpenerSource,
    /waitForRouteDisplay/,
    'long-lived route navigation must require positive Xorg display proof',
  );
  assert.equal(
    /if \(inspection\.success && displayName\)/.test(routeOpenerSource),
    false,
    'route A readiness must not deadlock on two-route global readiness',
  );
  assert.match(
    routeOpenerSource,
    /AGENT_BROWSER_REMOTE_VIEW_SCRIPT_ROOT/,
    'the installed route opener must resolve its inspector from the installed script root',
  );
  assert.match(
    routeOpenerSource,
    /AGENT_BROWSER_GUACAMOLE_BASE_URL/,
    'database-derived route URLs must use an explicit Guacamole base URL',
  );
  assert.equal(
    /const baseUrl = process\.env\.AGENT_BROWSER_REMOTE_VIEW_URL/.test(routeOpenerSource),
    false,
    'a selected route viewer URL must never become the base for another route',
  );
  assert.match(
    routeOpenerSource,
    /Object\.hasOwn\(process\.env, key\)/,
    'an explicitly cleared route-pool env value must not reload stale persisted state',
  );
  assert.match(
    routeOpenerSource,
    /'--data-binary', '@-'/,
    'Guacamole password fallback must pass form data through stdin',
  );
  assert.equal(
    routeOpenerSource.includes('`password=${auth.password}`'),
    false,
    'Guacamole passwords must not appear in curl argv',
  );
  const readinessScript = installedFiles.find(
    (path) => basename(path) === 'smoke-rdp-guac-route-pool-readiness.js',
  );
  const readinessSource = readFileSync(readinessScript, 'utf8');
  assert.match(readinessSource, /'--data-binary',\s*'@-'/);
  assert.equal(readinessSource.includes('`password=${password}`'), false);
  const environmentLoader = installedFiles.find(
    (path) => path.endsWith('/scripts/lib/agent-browser-env.js'),
  );
  assert.ok(environmentLoader, 'the installed readiness script must retain its environment-loader dependency');
  assert.match(readFileSync(environmentLoader, 'utf8'), /export function loadAgentBrowserEnv/);
  const routeSync = installedFiles.find(
    (path) => basename(path) === 'sync-rdp-guac-route-specific-user-pool.sh',
  );
  const routeSyncSource = readFileSync(routeSync, 'utf8');
  assert.match(routeSyncSource, /ROUTE_USER_HELPER=.*rdp-route-user-pool\.py/);
  assert.match(
    routeSyncSource,
    /printf '%s' "\$ROUTE_USER_POOL_JSON" \| python3 "\$ROUTE_USER_HELPER" sql/,
    'canonical route-user JSON must reach the SQL renderer through stdin',
  );
  assert.equal(
    /python3 - \\\n[^]*?\$PASS_A/.test(routeSyncSource),
    false,
    'route passwords must not be passed to Python through argv',
  );
  assert.match(
    routeOpenerSource,
    /agentBrowserTimeoutMs[^]*?\?\? 600000/,
    'slow route-browser commands must retain the bounded ten-minute budget',
  );
  const agentHome = join(home, '.agent-browser');
  mkdirSync(agentHome, { recursive: true });
  writeFileSync(
    join(agentHome, '.env'),
    `AGENT_BROWSER_RDP_ROUTE_POOL_JSON=${JSON.stringify([
      { id: 'legacy-a', routeId: 'guacamole:99', frameUrl: 'http://legacy/a' },
      { id: 'legacy-b', routeId: 'guacamole:100', frameUrl: 'http://legacy/b' },
    ])}\n`,
  );
  writeFileSync(
    join(fakeBin, 'docker'),
    '#!/usr/bin/env bash\nprintf "1\\tAgent Browser RDP Route A\\n2\\tAgent Browser RDP Route B\\n"\n',
  );
  chmodSync(join(fakeBin, 'docker'), 0o755);
  const persistedRouteDriftProbe = spawnSync(
    process.execPath,
    [routeOpener, '--dry-run'],
    {
      encoding: 'utf8',
      env: {
        ...fixtureEnv,
        HOME: home,
        PATH: `${fakeBin}:/usr/bin:/bin`,
        AGENT_BROWSER_RDP_ROUTE_POOL_JSON: '',
        AGENT_BROWSER_GUACAMOLE_BASE_URL: 'http://127.0.0.1:8092/guacamole/',
      },
    },
  );
  assert.equal(
    persistedRouteDriftProbe.status,
    0,
    `${persistedRouteDriftProbe.stdout}${persistedRouteDriftProbe.stderr}`,
  );
  assert.deepEqual(
    JSON.parse(persistedRouteDriftProbe.stdout).selectedRoutes.map(
      (route) => route.routeId,
    ),
    ['guacamole:1', 'guacamole:2'],
    'an explicit empty route-pool env value must suppress stale persisted route JSON',
  );
  const installedBinaryInode = statSync(installedBinary).ino;
  const routeOpenerInode = statSync(routeOpener).ino;

  const secondApply = runInstaller(installRoot, ['--apply', '--json']);
  assert.equal(
    secondApply.status,
    0,
    `second workstation install apply must succeed:\n${secondApply.stdout}${secondApply.stderr}`,
  );
  const secondApplyPayload = assertJsonSuccess(secondApply.stdout, 'second apply');
  assert.equal(secondApplyPayload.state, 'already_selected');
  assert.equal(secondApplyPayload.complete, true);
  assert.equal(secondApplyPayload.ready, false);
  assert.equal(secondApplyPayload.mutated, false);
  assert.equal(secondApplyPayload.runtimeCensusTransaction, firstApplyPayload.runtimeCensusTransaction);
  assert.deepEqual(
    treeManifest(installRoot, transactionLedgerPaths),
    firstManifest,
    'a second apply must leave payload byte content and file modes unchanged',
  );
  assert.equal(readdirSync(transactionStore).length, 1, 'second apply must reuse the original transaction');
  assert.deepEqual(
    readdirSync(transactionArtifactStore),
    firstMigrationArtifacts,
    'second apply must retain exactly the original Service State artifacts',
  );
  const configurationPlan = runInstaller(installRoot, ['--apply', '--dashboard-port', '4999', '--json']);
  assert.equal(configurationPlan.status, 0, configurationPlan.stderr);
  const plan = assertJsonSuccess(configurationPlan.stdout, 'same-binary configuration apply');
  assert.equal(plan.state, 'planned');
  assert.equal(plan.mutated, false);
  assert.equal(plan.complete, false);
  assert.equal(plan.dashboardPort, 4999);
  const planText = runInstaller(installRoot, ['--apply', '--dashboard-port', '4999', '--guacamole-port', '4998']);
  assert.equal(planText.status, 0, planText.stderr);
  assert.match(planText.stdout, /^Workstation install configuration plan for .* No changes made\.$/m);
  assert.match(planText.stdout, /^  Proposed dashboard port: 4999$/m);
  assert.match(planText.stdout, /^  Proposed Guacamole port: 4998$/m);
  assert.doesNotMatch(planText.stdout, /apply complete|Accepted transaction:/);

  const alreadySelectedText = runInstaller(installRoot, ['--apply']);
  assert.equal(alreadySelectedText.status, 0, alreadySelectedText.stderr);
  assert.match(alreadySelectedText.stdout, /^Agent Browser .* is already selected\. No changes made\.$/m);
  assert.ok(alreadySelectedText.stdout.split('\n').includes(
    `  Accepted transaction: ${firstApplyPayload.runtimeCensusTransaction}`,
  ));
  assert.doesNotMatch(alreadySelectedText.stdout, /apply complete|Proposed .* port:/);
  assert.equal(readdirSync(transactionStore).length, 1);
  assert.deepEqual(readFileSync(firstApplyPayload.runtimeCensusTransaction), originalReceipt);
  assert.deepEqual(treeManifest(installRoot, transactionLedgerPaths), firstManifest);
  assertTransactionTerminal(transactionStore, 'accepted');
  assert.equal(
    statSync(installedBinary).ino,
    installedBinaryInode,
    'a no-op second apply must preserve the installed binary inode',
  );
  assert.equal(
    statSync(routeOpener).ino,
    routeOpenerInode,
    'a no-op second apply must preserve versioned support-file inodes',
  );

  const baselineSelectorTarget = readlinkSync(currentSelector);
  const baselineGenerationRoot = resolve(dirname(currentSelector), baselineSelectorTarget);
  const baselineGenerationManifest = treeManifest(baselineGenerationRoot);
  const baselineStableBinaryTarget = readlinkSync(stableBinary);
  // A disposable ELF trailer changes executable identity without changing behavior.
  const upgradeBinary = join(fixtureRoot, 'upgrade-agent-browser');
  copyFileSync(agentBrowser, upgradeBinary);
  appendFileSync(upgradeBinary, '\nagent-browser installer fixture upgrade\n');
  assert.notEqual(sha256(upgradeBinary), fixtureBinarySha256);
  const failurePhases = [
    'binary-staged',
    'support-staged',
    'units-staged',
    'generation-preflight-ready',
    'generation-staged',
    'selector-staged',
    'selector-committed',
  ];
  for (const [index, phase] of failurePhases.entries()) {
    const beforeTransactions = new Set(readdirSync(transactionStore));
    const failedUpgrade = runInstaller(
      installRoot,
      ['--apply', '--dashboard-port', String(4800 + index), '--json'],
      { AGENT_BROWSER_WORKSTATION_FAIL_AFTER: phase },
      upgradeBinary,
    );
    assert.notEqual(
      failedUpgrade.status,
      0,
      `failure injection after ${phase} must return a nonzero status`,
    );
    assert.equal(
      readlinkSync(currentSelector),
      baselineSelectorTarget,
      `${phase} failure must preserve the selected generation`,
    );
    assert.deepEqual(
      treeManifest(baselineGenerationRoot),
      baselineGenerationManifest,
      `${phase} failure must leave the selected generation byte-identical`,
    );
    assert.equal(
      readlinkSync(stableBinary),
      baselineStableBinaryTarget,
      `${phase} failure must preserve the stable command link`,
    );
    assertGenerationStoreHealthy(generationStore);
    assert.equal(
      readdirSync(transactionStore).length,
      beforeTransactions.size + 1,
      `${phase} failure must write exactly one durable transaction`,
    );
    const addedTransactions = readdirSync(transactionStore).filter((name) => !beforeTransactions.has(name));
    assert.equal(addedTransactions.length, 1, `${phase} failure must publish one attributable transaction`);
    assertTransactionTerminal(transactionStore, 'failed_preserved_old_generation', addedTransactions[0]);
  }

  const previousMcp = await startFixtureMcp(join(baselineGenerationRoot, 'bin', 'agent-browser'));
  const beforeUpgradeClients = JSON.parse(runInstaller(installRoot, ['--dry-run', '--json']).stdout);
  assert.equal(beforeUpgradeClients.installedMcpClients.clients.some((client) => client.identity.pid === previousMcp.child.pid), true);
  const transactionsBeforeUpgrade = new Set(readdirSync(transactionStore));
  const upgradedApply = runInstaller(
    installRoot,
    ['--apply', '--dashboard-port', '4999', '--json'],
    {},
    upgradeBinary,
  );
  assert.equal(
    upgradedApply.status,
    0,
    `changed workstation payload must select successfully:\n${upgradedApply.stdout}${upgradedApply.stderr}`,
  );
  assertJsonSuccess(upgradedApply.stdout, 'changed payload apply');
  await waitFixtureMcpExit(previousMcp);
  const acceptedStatus = JSON.parse(runInstaller(installRoot, ['status', '--json']).stdout);
  // The preceding failure injections share the ledger. Bind the retirement
  // receipt to this apply and the selected generation, independent of clock order.
  const added = readdirSync(transactionStore).filter((name) => !transactionsBeforeUpgrade.has(name));
  assert.equal(added.length, 1);
  const upgradePath = JSON.parse(upgradedApply.stdout).runtimeCensusTransaction;
  assert.equal(upgradePath, join(transactionStore, added[0]));
  const upgrade = JSON.parse(readFileSync(upgradePath, 'utf8'));
  assert.equal(upgrade.state, 'accepted');
  assert.equal(upgrade.candidateGenerationId, acceptedStatus.selectedGenerationId);
  assert.equal(upgrade.mcpClientRetirement.state, 'ready');
  assert.equal(upgrade.mcpClientRetirement.reconnectRequired, true);
  const freshMcp = await startFixtureMcp(stableBinary);
  assert.notEqual(freshMcp.child.pid, previousMcp.child.pid);
  const currentClients = JSON.parse(runInstaller(installRoot, ['--dry-run', '--json']).stdout).installedMcpClients;
  assert.equal(currentClients.staleCount, 0);
  assert.equal(currentClients.clients.some((client) => client.identity.pid === freshMcp.child.pid), true);
  freshMcp.child.stdin.end();
  await waitFixtureMcpExit(freshMcp);

  // Doctor independently detects a host that reconnects to a pinned old binary.
  const pinnedOldMcp = await startFixtureMcp(join(baselineGenerationRoot, 'bin', 'agent-browser'));
  const doctor = spawnSync(agentBrowser, ['install', 'doctor', '--json'], {
    cwd: fixtureRoot, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024,
    env: fixtureProcessEnv(installRoot, { AGENT_BROWSER_HOME: join(installRoot, '.agent-browser') }),
  });
  const doctorPayload = JSON.parse(doctor.stdout);
  assert.equal(doctorPayload.data.installedMcpClients.staleCount, 1);
  assert.equal(doctorPayload.data.issues.some((issue) => issue.code === 'installed_mcp_clients_not_current'), true);
  assert.equal(doctorPayload.success, false);
  pinnedOldMcp.child.stdin.end();
  await waitFixtureMcpExit(pinnedOldMcp);

  const upgradedSelectorTarget = readlinkSync(currentSelector);
  assert.notEqual(
    upgradedSelectorTarget,
    baselineSelectorTarget,
    'a changed unit payload must select a distinct runtime generation',
  );
  assert.ok(
    existsSync(baselineGenerationRoot),
    'the prior runtime generation must remain available for rollback acceptance',
  );
  assert.match(
    readFileSync(
      join(resolve(dirname(currentSelector), upgradedSelectorTarget), 'units', 'agent-browser-dashboard.service'),
      'utf8',
    ),
    /AGENT_BROWSER_DASHBOARD_PORT=4999/,
    'the selected generation must contain the changed unit payload',
  );
  assertGenerationStoreHealthy(generationStore);

  const gcPreview = runInstaller(installRoot, ['gc', '--dry-run', '--json']);
  assert.equal(gcPreview.status, 0, gcPreview.stderr);
  const gcPreviewPayload = JSON.parse(gcPreview.stdout);
  assert.ok(
    gcPreviewPayload.retained.some(
      (entry) =>
        entry.generationId === baselineSelectorTarget.split('/').at(-1) &&
        entry.reasonCodes.includes('transaction_old_generation'),
    ),
    'generation gc must retain an old generation referenced by rollback evidence',
  );
  assert.ok(
    gcPreviewPayload.retained.some(
      (entry) =>
        entry.generationId === upgradedSelectorTarget.split('/').at(-1) &&
        entry.reasonCodes.includes('selected_generation'),
    ),
    'generation gc must retain the selected generation',
  );
  assert.ok(existsSync(baselineGenerationRoot), 'gc dry-run must not delete candidates');

  const generationStoreBeforeReconcile = new Map(
    readdirSync(generationStore).map((generationId) => [
      generationId,
      treeManifest(join(generationStore, generationId)),
    ]),
  );
  const selectorBeforeReconcile = readlinkSync(currentSelector);
  const reconcile = runInstaller(installRoot, ['reconcile', '--json']);
  assert.notEqual(
    reconcile.status,
    null,
    `workstation reconcile must finish through the public command interface: signal=${reconcile.signal} error=${reconcile.error?.message || 'none'}\n${reconcile.stdout}${reconcile.stderr}`,
  );
  assert.ok(
    Buffer.byteLength(reconcile.stdout || '', 'utf8') <= 16 * 1024 * 1024,
    `workstation reconcile JSON must stay within 16 MiB; observed ${Buffer.byteLength(reconcile.stdout || '', 'utf8')} bytes`,
  );
  assert.doesNotMatch(
    `${reconcile.stdout}${reconcile.stderr}`,
    /Usage:/,
    'workstation reconcile must be accepted as an operational command',
  );
  const reconcilePayload = JSON.parse(reconcile.stdout);
  assert.equal(
    reconcile.status,
    0,
    `workstation reconcile must succeed:\n${reconcile.stdout}${reconcile.stderr}`,
  );
  assert.equal(reconcilePayload.schemaVersion, 'agent-browser.runtime-monitor.v1');
  assert.equal(reconcilePayload.state, 'healthy');
  assert.equal(reconcilePayload.effects?.generations?.mode, 'apply');
  assert.equal(
    readlinkSync(currentSelector),
    selectorBeforeReconcile,
    'workstation reconcile must not select or replace a payload generation',
  );
  for (const generationId of reconcilePayload.effects.generations.removed) {
    assert.equal(
      existsSync(join(generationStore, generationId)),
      false,
      `workstation reconcile must remove unreferenced generation ${generationId}`,
    );
  }
  for (const retained of reconcilePayload.effects.generations.retained) {
    assert.deepEqual(
      treeManifest(join(generationStore, retained.generationId)),
      generationStoreBeforeReconcile.get(retained.generationId),
      `workstation reconcile must not mutate retained generation ${retained.generationId}`,
    );
  }

  const selectedAfterUpgrade = resolve(dirname(currentSelector), readlinkSync(currentSelector));
  const generationManifestPath = join(selectedAfterUpgrade, 'generation.json');
  const generationManifestMode = lstatSync(generationManifestPath).mode & 0o777;
  chmodSync(generationManifestPath, generationManifestMode | 0o200);
  const writableGenerationApply = runInstaller(
    installRoot, ['--apply', '--dashboard-port', '4999', '--json'], {}, upgradeBinary,
  );
  assert.notEqual(
    writableGenerationApply.status,
    0,
    'apply must reject a writable selected generation before staging',
  );
  assert.match(
    `${writableGenerationApply.stdout}${writableGenerationApply.stderr}`,
    /generation entry is writable/,
  );
  chmodSync(generationManifestPath, generationManifestMode);

  const missingUnitPath = join(
    selectedAfterUpgrade,
    'units',
    'agent-browser-guacamole-postgres-backup.service',
  );
  const generationUnitDir = dirname(missingUnitPath);
  const generationUnitDirMode = lstatSync(generationUnitDir).mode & 0o777;
  chmodSync(generationUnitDir, generationUnitDirMode | 0o200);
  unlinkSync(missingUnitPath);
  chmodSync(generationUnitDir, generationUnitDirMode);
  const incompleteGenerationApply = runInstaller(
    installRoot, ['--apply', '--dashboard-port', '4999', '--json'], {}, upgradeBinary,
  );
  assert.notEqual(
    incompleteGenerationApply.status,
    0,
    'apply must reject an incomplete selected generation before staging',
  );
  assert.match(
    `${incompleteGenerationApply.stdout}${incompleteGenerationApply.stderr}`,
    /current runtime generation is incomplete/,
  );

  writeFileSync(commandLog, '');
  const failedApply = runInstaller(
    failedInstallRoot,
    ['--apply', '--json'],
    { AGENT_BROWSER_WORKSTATION_FAIL_AFTER: 'units-staged' },
  );
  assert.notEqual(
    failedApply.status,
    0,
    'failure injection after units-staged must return a nonzero status',
  );
  const failedCoordination = new Set(['workstation.lock', 'workstation.guard', 'workstation.owner.json']
    .map(name => join(failedInstallRoot, '.agent-browser/convergence', name)));
  for (const path of failedCoordination) {
    if (existsSync(path)) assert.ok(readFileSync(path).length <= 8192,
      'retained writer diagnostics must stay bounded');
  }
  const failedRegularFiles = regularFiles(failedInstallRoot).filter(
    path => !failedCoordination.has(path),
  );
  assert.equal(
    failedRegularFiles.length,
    1,
    'a failed first apply must retain only its transaction and bounded writer diagnostics',
  );
  assert.match(failedRegularFiles[0], /runtime-adoption\/transactions\/upgrade-.*\.json$/);
  assertTransactionTerminal(
    join(failedInstallRoot, '.agent-browser', 'runtime-adoption', 'transactions'),
    'failed_preserved_old_generation',
  );
  assert.equal(
    readFileSync(commandLog, 'utf8')
      .split('\n')
      .filter((line) => /\b(enable|start|restart)\b/.test(line))
      .length,
    0,
    'a failed apply must not activate systemd units',
  );

  const failedWriterTransactionStore = join(failedInstallRoot, '.agent-browser/runtime-adoption/transactions');
  const beforeRecoveryTransactions = new Set(readdirSync(failedWriterTransactionStore));
  const afterFailedWriter = runInstaller(failedInstallRoot, ['--apply']);
  assert.equal(afterFailedWriter.status, 0, afterFailedWriter.stderr);
  assert.match(afterFailedWriter.stdout, /^Workstation install apply complete for /m);
  assert.doesNotMatch(afterFailedWriter.stdout, /No changes made|Proposed .* port:/);
  const recoveryTransactions = readdirSync(failedWriterTransactionStore)
    .filter(name => !beforeRecoveryTransactions.has(name));
  assert.equal(recoveryTransactions.length, 1, 'writer recovery must publish one attributable transaction');
  assertTransactionTerminal(failedWriterTransactionStore, 'accepted', recoveryTransactions[0]);

  const staleDrainPath = join(
    drainBlockedRoot,
    '.agent-browser',
    'runtime-adoption',
    'admission-drain.json',
  );
  mkdirSync(dirname(staleDrainPath), { recursive: true });
  writeFileSync(staleDrainPath, '{}');
  const legacyMarkerApply = runInstaller(drainBlockedRoot, ['--apply', '--json']);
  assert.equal(legacyMarkerApply.status, 0, legacyMarkerApply.stderr);
  assertJsonSuccess(legacyMarkerApply.stdout, 'legacy-marker apply');
  assertTransactionTerminal(join(drainBlockedRoot, '.agent-browser/runtime-adoption/transactions'), 'accepted');
  assert.equal(readFileSync(staleDrainPath, 'utf8'), '{}',
    'a malformed legacy marker must neither block nor be rewritten');
  assert.ok(existsSync(join(drainBlockedRoot, '.local', 'lib', 'agent-browser', 'generations')));
  for (const shape of ['valid', 'directory']) {
    rmSync(staleDrainPath, { recursive: true, force: true });
    if (shape === 'valid') {
      writeFileSync(staleDrainPath, JSON.stringify({
        schemaVersion: 'agent-browser.runtime-adoption.v1',
        transactionId: 'unrelated-retained-upgrade', candidateGenerationId: 'old',
        transactionRevision: 999, recordedAt: '2026-01-01T00:00:00Z',
      }));
    } else {
      mkdirSync(staleDrainPath);
      writeFileSync(join(staleDrainPath, 'sentinel'), 'preserve');
    }
    const beforeMarker = shape === 'valid' ? readFileSync(staleDrainPath, 'utf8') : treeManifest(staleDrainPath);
    const reapplied = runInstaller(drainBlockedRoot, ['--apply', '--json']);
    assert.equal(reapplied.status, 0, `${shape} legacy marker: ${reapplied.stderr}`);
    assertJsonSuccess(reapplied.stdout, `${shape} legacy-marker reapply`);
    assertTransactionTerminal(join(drainBlockedRoot, '.agent-browser/runtime-adoption/transactions'), 'accepted');
    assert.deepEqual(shape === 'valid' ? readFileSync(staleDrainPath, 'utf8') : treeManifest(staleDrainPath), beforeMarker,
      'legacy metadata must remain untouched');
  }


  const lockDir = join(lockedInstallRoot, '.agent-browser', 'convergence');
  mkdirSync(lockDir, { recursive: true });
  writeFileSync(join(lockDir, 'workstation.lock'), `${process.pid}\n`);
  writeFileSync(commandLog, '');
  const staleWriterApply = runInstaller(lockedInstallRoot, ['--apply', '--json']);
  assert.equal(staleWriterApply.status, 0, staleWriterApply.stderr);
  assertJsonSuccess(staleWriterApply.stdout, 'stale writer diagnostics apply');
  assertTransactionTerminal(
    join(lockedInstallRoot, '.agent-browser', 'runtime-adoption', 'transactions'),
    'accepted',
  );

  console.log('Workstation install source-free fixture passed');
} finally {
  for (const client of mcpClients) {
    if (client.child.exitCode === null && client.child.signalCode === null) client.child.kill('SIGKILL');
    await waitFixtureMcpExit(client).catch(() => {});
  }
  cleanupFixtureRuntimeHosts();
  makeTreeWritable(fixtureRoot);
  rmSync(fixtureRoot, { recursive: true, force: true });
}

function cleanupFixtureRuntimeHosts() {
  const result = spawnSync('/usr/bin/python3', [
    join(repoRoot, 'scripts', 'lib', 'fixture-runtime-cleanup.py'),
    home, fixtureRunId, fixtureBinarySha256,
  ], { encoding: 'utf8', timeout: 15_000 });
  assert.equal(result.status, 0,
    `Exact fixture-host cleanup failed; home retained at ${home}:\n${result.stdout}${result.stderr}`);
  const receipt = JSON.parse(result.stdout);
  assert.deepEqual(receipt.residue, []);
  console.log(`Fixture runtime-host cleanup passed: ${receipt.retired.length} owned hosts, zero residue`);
}

function makeTreeWritable(path) {
  if (!existsSync(path)) return;
  const metadata = lstatSync(path);
  if (metadata.isSymbolicLink()) return;
  if (metadata.isDirectory()) {
    chmodSync(path, 0o700);
    for (const entry of readdirSync(path)) {
      makeTreeWritable(join(path, entry));
    }
    return;
  }
  chmodSync(path, metadata.mode | 0o200);
}

function resolveAgentBrowser() {
  const configured = process.env.AGENT_BROWSER_FIXTURE_BIN;
  const candidates = [
    configured,
    join(repoRoot, 'cli', 'target', 'debug', 'agent-browser'),
    join(repoRoot, 'cli', 'target', 'release', 'agent-browser'),
    join(repoRoot, 'bin', `agent-browser-${process.platform}-${process.arch}`),
  ].filter(Boolean);
  const candidate = candidates.find((path) => existsSync(path));
  assert.ok(
    candidate,
    'Set AGENT_BROWSER_FIXTURE_BIN to the agent-browser binary under test',
  );
  return resolve(candidate);
}

function sha256(path) {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

async function waitFixtureMcpExit(client) {
  let timer;
  try {
    await Promise.race([client.exited, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('fixture MCP exit was not proven')), 10000);
    })]);
  } finally { clearTimeout(timer); }
}

async function startFixtureMcp(binary) {
  const child = spawn(binary, ['mcp', 'serve'], {
    cwd: fixtureRoot,
    env: fixtureProcessEnv(installRoot, { AGENT_BROWSER_HOME: join(installRoot, '.agent-browser') }),
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const exited = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('exit', resolve);
  });
  // Observe rejection immediately, including failure before the readiness wait.
  exited.catch(() => {});
  const client = { child, exited };
  mcpClients.push(client);
  child.stderr.resume();
  const lines = createInterface({ input: child.stdout });
  const ready = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('fixture MCP initialization timed out')), 10000);
    child.once('exit', () => { clearTimeout(timer); reject(new Error('fixture MCP exited before initialization')); });
    lines.on('line', (line) => {
      let response;
      try { response = JSON.parse(line); } catch { return; }
      if (response.id === 1) {
        if (response.error) { clearTimeout(timer); reject(new Error('fixture MCP initialization failed')); return; }
        child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
        child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} })}\n`);
      }
      if (response.id !== 2) return;
      clearTimeout(timer);
      if (response.error || !response.result?.tools?.some((tool) => tool.name === 'browser_open')) {
        reject(new Error('fixture MCP workflow catalog unavailable'));
      } else resolve();
    });
  });
  child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: {
    protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 'install-fixture', version: '1' },
  } })}\n`);
  await ready;
  return client;
}

function runInstaller(root, flags, extraEnv = {}, binary = agentBrowser) {
  return spawnSync(binary, ['install', 'workstation', ...flags], {
    cwd: fixtureRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    env: fixtureProcessEnv(root, extraEnv),
  });
}

function fixtureProcessEnv(root, extraEnv = {}) {
  return {
    ...fixtureEnv, HOME: home,
    XDG_CONFIG_HOME: join(xdgRoot, 'config'),
    XDG_DATA_HOME: join(xdgRoot, 'data'),
    XDG_STATE_HOME: join(xdgRoot, 'state'),
    XDG_CACHE_HOME: join(xdgRoot, 'cache'),
    XDG_RUNTIME_DIR: join(xdgRoot, 'runtime'),
    PATH: `${fakeBin}:/usr/bin:/bin`,
    AGENT_BROWSER_WORKSTATION_ROOT: root,
    AGENT_BROWSER_WORKSTATION_COMMAND_LOG: commandLog,
    ...extraEnv,
  };
}

function assertWorkstationInterface() {
  const help = spawnSync(agentBrowser, ['install', '--help'], {
    cwd: fixtureRoot,
    encoding: 'utf8',
    env: {
      ...fixtureEnv,
      HOME: home,
      PATH: `${fakeBin}:/usr/bin:/bin`,
    },
  });
  assert.equal(
    help.status,
    0,
    `install help must succeed before running the fixture:\n${help.stdout}${help.stderr}`,
  );
  assert.match(
    `${help.stdout}${help.stderr}`,
    /install workstation/,
    'binary does not expose the required `agent-browser install workstation` interface',
  );
}

function assertJsonSuccess(stdout, label) {
  assert.ok(stdout.trim(), `${label} must emit JSON`);
  let payload;
  try {
    payload = JSON.parse(stdout);
  } catch (error) {
    assert.fail(`${label} emitted invalid JSON: ${error.message}\n${stdout}`);
  }
  assert.equal(payload.success, true, `${label} JSON must report success`);
  return payload;
}

function assertMigrationArtifactRoles(entries, expectedPerRole) {
  for (const suffix of [
    '.state.before.json',
    '.state.candidate.json',
    '.state.migration-receipt.json',
  ]) {
    assert.equal(
      entries.filter((entry) => entry.endsWith(suffix)).length,
      expectedPerRole,
      `migration artifacts must include ${expectedPerRole} ${suffix} file(s)`,
    );
  }
}

function installCommandShim(command) {
  const path = join(fakeBin, command);
  writeFileSync(path, `#!/usr/bin/env bash
set -euo pipefail
printf '%s' '${command}' >>"$AGENT_BROWSER_WORKSTATION_COMMAND_LOG"
printf ' %q' "$@" >>"$AGENT_BROWSER_WORKSTATION_COMMAND_LOG"
printf '\\n' >>"$AGENT_BROWSER_WORKSTATION_COMMAND_LOG"
`);
  chmodSync(path, 0o755);
}

function regularFiles(root) {
  if (!existsSync(root)) return [];
  const paths = [];
  visit(root, (path) => {
    if (lstatSync(path).isFile()) paths.push(path);
  });
  return paths.sort();
}

function treeManifest(root, ignored = new Set()) {
  if (!existsSync(root)) return [];
  const manifest = [];
  visit(root, (path) => {
    if (ignored.has(path)) return 'skip';
    const stat = lstatSync(path);
    const relative = path.slice(root.length + 1);
    const entry = {
      path: relative,
      mode: stat.mode & 0o777,
      type: stat.isDirectory() ? 'directory' : stat.isSymbolicLink() ? 'symlink' : 'file',
    };
    if (stat.isFile()) {
      entry.sha256 = createHash('sha256').update(readFileSync(path)).digest('hex');
    } else if (stat.isSymbolicLink()) {
      entry.target = readlinkSync(path);
    }
    manifest.push(entry);
  });
  return manifest.sort((left, right) => left.path.localeCompare(right.path));
}

function visit(root, callback) {
  if (!existsSync(root)) return;
  for (const entry of readdirSync(root).sort()) {
    const path = join(root, entry);
    const decision = callback(path);
    if (decision !== 'skip' && lstatSync(path).isDirectory()) {
      visit(path, callback);
    }
  }
}

function assertGenerationStoreHealthy(generationStore) {
  for (const generationId of readdirSync(generationStore)) {
    const generationRoot = join(generationStore, generationId);
    for (const relative of [
      join('bin', 'agent-browser'),
      join('support', 'manifest.json'),
      join('units', 'agent-browser-dashboard-backend.service'),
      join('units', 'agent-browser-dashboard.service'),
      'generation.json',
    ]) {
      assert.ok(
        existsSync(join(generationRoot, relative)),
        `runtime generation ${generationId} must contain ${relative}`,
      );
    }
    for (const entry of treeManifest(generationRoot)) {
      assert.equal(
        entry.mode & 0o222,
        0,
        `runtime generation ${generationId} must be sealed: ${entry.path}`,
      );
    }
  }
}

function assertTransactionTerminal(transactionStore, expectedState, transactionName) {
  const transactions = readdirSync(transactionStore)
    .filter((name) => transactionName === undefined || name === transactionName)
    .map((name) => {
      const path = join(transactionStore, name);
      return {
        path,
        modifiedAt: statSync(path).mtimeMs,
        payload: JSON.parse(readFileSync(path, 'utf8')),
      };
    })
    .sort((left, right) => right.modifiedAt - left.modifiedAt);
  assert.ok(transactions.length > 0, 'installer must retain at least one transaction');
  assert.equal(
    transactions[0].payload.state,
    expectedState,
    `latest transaction must end in ${expectedState}`,
  );
  assert.ok(
    Array.isArray(transactions[0].payload.checkpoints) &&
      transactions[0].payload.checkpoints.length > 0,
    'latest transaction must retain checkpoint history',
  );
}

// Synchronization files may be initialized and hold owner diagnostics during reads.
// Every persisted runtime record and its bytes remain checked.
function liveStateManifest() {
  const coordination = new Set(['home/.agent-browser/runtime-host-ingress.json.lock', 'home/.agent-browser/service/state.json.lock']);
  return treeManifest(fixtureRoot, ignoredFixturePaths()).filter((entry) => {
    if (coordination.has(entry.path)) {
      assert.equal(entry.type, 'file');
      assert.ok(readFileSync(join(fixtureRoot, entry.path)).length <= 4096,
        'coordination metadata must remain bounded');
      return false;
    }
    return !['home/.agent-browser', 'home/.agent-browser/service'].includes(entry.path);
  });
}

function ignoredFixturePaths() {
  return new Set([
    commandLog,
    agentBrowser.startsWith(fixtureRoot) ? agentBrowser : '',
  ]);
}
