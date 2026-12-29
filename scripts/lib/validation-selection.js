export const VALIDATION_SELECTION_SCHEMA_VERSION = 'agent-browser.validation-selection.v2';
export const VALIDATION_SELECTION_VERSION = VALIDATION_SELECTION_SCHEMA_VERSION;

const JOB_KEYS = Object.freeze(['docs', 'versionSync', 'rustQuality', 'rust', 'dashboard', 'serviceClient', 'repositoryTooling', 'workstation']);

/** Classifies changed paths without reading Git, the filesystem, or process environment. */
export function classifyValidationSelection(files) {
  const changedFiles = normalizeFiles(files);
  if (changedFiles.length === 0) return result({ changedFiles, tier: 'none', reasons: ['no changed files'] });
  if (changedFiles.some(isMaterialDependencyOrToolchain)) return broadResult(changedFiles, [], ['material dependency or toolchain change fails safe to broad presubmit']);
  if (changedFiles.some(isClassifierOrWorkflow)) return broadResult(changedFiles, [], ['classifier or workflow change fails safe to broad presubmit']);

  const perFile = changedFiles.map((file) => ({ file, surfaces: surfacesFor(file) }));
  const unknownFiles = perFile.filter(({ surfaces }) => surfaces.length === 0).map(({ file }) => file);
  const matchedSurfaces = [...new Set(perFile.flatMap(({ surfaces }) => surfaces))].sort();
  if (unknownFiles.length > 0) return broadResult(changedFiles, unknownFiles, ['unknown changed surface fails safe to broad presubmit'], matchedSurfaces);

  const jobs = emptyJobs();
  for (const surface of matchedSurfaces) enableSurfaceJobs(jobs, surface);
  const tier = matchedSurfaces.length === 1 && matchedSurfaces[0] !== 'rust' ? matchedSurfaces[0] : 'focused';
  return result({
    changedFiles,
    tier,
    matchedSurfaces,
    jobs,
    rustCompartments: rustCompartmentsFor(changedFiles),
    serviceSmokes: changedFiles.some(isServiceSmokeSurface),
    reasons: matchedSurfaces.map((surface) => `${surface} surface selected`),
  });
}

export const selectValidation = classifyValidationSelection;

function broadResult(changedFiles, unknownFiles, reasons, matchedSurfaces = []) {
  return result({ changedFiles, tier: 'broad', matchedSurfaces, unknownFiles, jobs: allPresubmitJobs(), rustCompartments: allRustCompartments(), serviceSmokes: true, reasons });
}

function result({ changedFiles, tier, matchedSurfaces = [], unknownFiles = [], jobs = emptyJobs(), rustCompartments = [], serviceSmokes = false, reasons }) {
  const normalizedJobs = { ...emptyJobs(), ...jobs, versionSync: true };
  return Object.freeze({
    schemaVersion: VALIDATION_SELECTION_SCHEMA_VERSION,
    changedFiles: Object.freeze([...changedFiles]),
    tier,
    matchedSurfaces: Object.freeze([...matchedSurfaces].sort()),
    unknownFiles: Object.freeze([...unknownFiles].sort()),
    jobs: Object.freeze(normalizedJobs),
    rustCompartments: Object.freeze([...rustCompartments].sort()),
    serviceSmokes,
    exclusions: Object.freeze(JOB_KEYS.filter((key) => !normalizedJobs[key])),
    reasons: Object.freeze([...reasons]),
  });
}

function emptyJobs() { return Object.fromEntries(JOB_KEYS.map((key) => [key, false])); }
function allPresubmitJobs() { return { ...emptyJobs(), docs: true, versionSync: true, rustQuality: true, rust: true, dashboard: true, serviceClient: true, repositoryTooling: true, workstation: true }; }
function enableSurfaceJobs(jobs, surface) {
  if (surface === 'docs') jobs.docs = true;
  if (surface === 'dashboard') jobs.dashboard = true;
  if (surface === 'service-client') jobs.serviceClient = true;
  if (surface === 'repository-tooling') jobs.repositoryTooling = true;
  if (surface === 'workstation') jobs.workstation = true;
  if (surface === 'rust') { jobs.rustQuality = true; jobs.rust = true; }
}

function normalizeFiles(files) {
  if (!Array.isArray(files) || files.some((file) => typeof file !== 'string' || !file.trim())) return ['__unknown_invalid_changed_surface__'];
  return [...new Set(files.map((file) => file.trim()))].sort();
}

export const railRegressionChecks = new Map([
  ['scripts/test-native-task-selection.cjs', 'test:native-task-selection'],
  ['scripts/test-native-tab-continuity.cjs', 'test:native-task-selection'],
  ['scripts/fixtures/native-task-selection.tsx', 'test:native-task-selection'],
  ['scripts/fixtures/compact-native-workspace.tsx', 'test:compact-native-workspace'],
  ['scripts/fixtures/subsystem-health.tsx', 'test:dashboard-subsystem-health'],
  ['scripts/test-dashboard-subsystem-health.cjs', 'test:dashboard-subsystem-health'],
  ['scripts/test-dashboard-managed-workspace.ts', 'test:dashboard-managed-workspace'],
  ['scripts/fixtures/tab-expiry-rail.tsx', 'test:tab-expiry-rail'],
  ['scripts/test-tab-expiry-rail.cjs', 'test:tab-expiry-rail'],
  ['scripts/fixtures/manual-browser-launch.tsx', 'test:manual-browser-launch'],
  ['scripts/test-manual-browser-launch.cjs', 'test:manual-browser-launch'],
  ['scripts/lib/fixture-installed-browser-picker.js', 'test:manual-browser-launch'],
  ['scripts/fixtures/teach-desktop.tsx', 'test:teach-desktop'],
  ['scripts/test-teach-desktop.cjs', 'test:teach-desktop'],
  ['packages/dashboard/src/components/teach-desktop.tsx', 'test:teach-desktop'],
  ['packages/dashboard/src/lib/native-teaching-capture.ts', 'test:teach-desktop'],
  ['scripts/test-browser-mode-inspection.cjs', 'test:browser-mode-inspection'],
  ['scripts/test-taught-guide-discovery.mjs', 'test:taught-guide-discovery'],
  ['scripts/test-teaching-job-workflow.cjs', 'test:teaching-job-workflow'],
  ['scripts/test-dashboard-siteguides.cjs', 'test:dashboard-siteguides'],
  ['scripts/test-workspace-toolbar.cjs', 'test:workspace-toolbar'],
  ['scripts/test-dashboard-subsystem-health.ts', 'test:dashboard-subsystem-health'],
  ['scripts/test-dashboard-subsystem-health.cjs', 'test:dashboard-subsystem-health'],
  ['packages/dashboard/src/components/subsystem-health.tsx', 'test:dashboard-subsystem-health'],
  ['packages/dashboard/src/lib/subsystem-health.ts', 'test:dashboard-subsystem-health'],
  ['scripts/test-native-browser-windows.cjs', 'test:native-browser-windows'],
  ['scripts/fixtures/native-browser-windows.tsx', 'test:native-browser-windows'],
  ['scripts/test-native-rail.ts', 'test:native-rail'],
  ['scripts/test-dashboard-workspace-startup.cjs', 'test:dashboard-workspace-startup'],
  ['scripts/fixtures/workspace-startup.tsx', 'test:dashboard-workspace-startup'],
]);

function surfacesFor(file) {
  const surfaces = [];
  if (isDocsOrGovernance(file)) surfaces.push('docs');
  if (file === 'scripts/test-dashboard-sanitizer.cjs' || file === 'scripts/test-dashboard-sanitizer-shield.cjs' || railRegressionChecks.has(file) || file.startsWith('packages/dashboard/') || ['scripts/test-compact-native-workspace.cjs', 'scripts/test-dashboard-failure-observation.js', 'scripts/test-dashboard-read-coordinator.ts', 'scripts/test-dashboard-view-streams.js', 'scripts/test-dashboard-guacamole-connection-sharing.ts', 'scripts/test-dashboard-launcher-eligibility.js', 'scripts/test-dashboard-service-trace.js', 'scripts/test-dashboard-superuser-operator-agent.js', 'scripts/test-dashboard-workspace-nodes.js', 'scripts/test-dashboard-workspace-navigator.js', 'scripts/test-dashboard-profile-allocation.js', 'scripts/test-native-window-inventory.ts'].includes(file)) surfaces.push('dashboard');
  if (isAuthenticationSkillSurface(file) || isServiceClient(file) || isAuthCompositionSurface(file) || /^scripts\/test-login-(?:progress|discovery|recovery|verification|continuation|workflow)\.mjs$/.test(file)) surfaces.push('service-client');
  if (isRepositoryTooling(file)) surfaces.push('repository-tooling');
  if (isWorkstationOrRelease(file)) surfaces.push('workstation');
  if (isRustSource(file)) surfaces.push('rust');
  return surfaces;
}

function isDocsOrGovernance(file) {
  return (
    file.startsWith('docs/') ||
    file === 'agent-surface.json' ||
    file === 'AGENTS.md' || file === 'CONTEXT.md' ||
    file === '.governance/policy-context.json' ||
    file === 'README.md' ||
    file === 'ROADMAP.md' ||
    /^RUNBOOK(?:-.+)?\.md$/.test(file) ||
    file.startsWith('skills/')
  ) && !file.startsWith('docs/dev/contracts/');
}
export function isViewerInputPresentationSurface(file) {
  return [
    'scripts/run-paired-native-viewer.py',
    'scripts/smoke-bound-viewer-outage.js',
    'scripts/smoke-mcp-workflow-handoff.js',
    'scripts/lib/viewer-input-presentation.js',
    'scripts/smoke-matched-viewer-input.js',
    'scripts/test-viewer-input-presentation.mjs',
    'scripts/viewer-x11-pixel-observer.py',
  ].includes(file);
}
function isServiceClient(file) {
  if (['scripts/sanitizer/protected-client.mjs', 'scripts/sanitizer/coverage-matrix.md'].includes(file)) return true;
  if (/^scripts\/sanitizer\/(?:[a-z_]+\.py|[a-z_]+\.md|README\.md)$/.test(file)) return true;
  if (isViewerInputPresentationSurface(file)) return true;
  if ([
    'scripts/test-p157-contract-oracle.js',
    'scripts/lib/fixture-admission-store.py',
    'scripts/lib/fixture-handoff-admission.js',
    'scripts/lib/fixture-reply-loss.js',
    'scripts/smoke-task-operation-recovery.mjs',
    'scripts/test-host-browser-guidance.mjs',
    'scripts/smoke-hosted-browser-attachment.mjs',
    'scripts/smoke-hosted-browser-restart-runner.mjs',
    'scripts/smoke-mcp-manual-login.py',
    'scripts/smoke-mcp-workflow-download.js',
    'scripts/smoke-siteguide-verification.js',
    'scripts/test-mcp-task-routing.py',
  ].includes(file)) return true;
  if (['scripts/test-login-playbook.js', 'scripts/test-login-playbook-hosted.js', 'scripts/test-native-receiving-browser.js'].includes(file)) return true;
  if (['scripts/test-taught-guide-discovery.mjs', 'scripts/test-native-image-challenge.js', 'scripts/test-task-briefing-client.js', 'scripts/test-teaching-draft.js', 'scripts/test-teaching-evidence.js', 'scripts/test-teaching-review.js', 'scripts/test-workspace-siteguides.mjs'].includes(file)) return true;
  if ([
    'scripts/lib/p47-viewer-client.js',
    'scripts/lib/p237_managed_operator_fixture.py',
    'scripts/test-p237-compact-live.cjs',
    'scripts/lib/p237_native_provider_fixture.py',
    'scripts/lib/p237_runtime_host_fixture.py',
    'scripts/lib/p571_human_handoff_fixture.py',
    'scripts/test-p237-native-selection.py',
    'scripts/lib/p904_mode_relaunch_fixture.py',
    'scripts/viewer-fixture-signals.py',
    'scripts/viewer-fixture-worker.py',
    'scripts/test-viewer-fixture-signals.py',
    'scripts/test-viewer-fixture-worker.py',
    'scripts/run-p46-stress-scenario.js',
    'scripts/smoke-service-request.js',
    'scripts/test-rdp-guac-readiness-failures-live.js',
    'scripts/smoke-remote-headed-utils.js',
    'scripts/test-p47-viewer-client-separation.js',
    'scripts/test-cross-seam-interlocks.js',
  ].includes(file)) return true;
  if (file === 'scripts/smoke-task-operation-continuation.mjs') return true;
  if (serviceSmokeFixtures.has(file)) return true;
  if (file === 'scripts/test-native-checkbox-assistance.js') return true;
  if (file === 'scripts/test-native-saved-login.js' || file === 'scripts/generate-client-recovery.js') return true;
  return file.startsWith('packages/client/') || file.startsWith('examples/service-client/') || file.startsWith('scripts/generate-service-') || file.startsWith('scripts/test-service-') || file.startsWith('docs/dev/contracts/') || file === 'cli/src/native/service_contracts.rs' || file === 'cli/src/native/service_request.rs' || file === 'cli/src/native/service_model.rs' || file.startsWith('cli/src/native/mcp');
}
function isRepositoryTooling(file) {
  if (['scripts/lib/development-runtime.js', 'scripts/lib/stable-time-launcher.sh', 'scripts/test-development-runtime.js'].includes(file)) return true;
  if (['scripts/postinstall.js', 'scripts/test-route-confusion-gates.js',
    'scripts/ci/rust-tests.sh', 'scripts/test-rust-dashboard-prerequisite.js', 'scripts/test-cargo-safe-capacity.js'].includes(file)) return true;
  if (['scripts/measure-command-latency.mjs', 'scripts/measure-click-history-cost.mjs', 'scripts/lib/synthetic-session-history.mjs'].includes(file)) return true;
  if (['scripts/measure-desktop-custody-cost.mjs', 'scripts/lib/click-store-trace.mjs', 'scripts/test-click-store-trace.mjs'].includes(file)) return true;
  if (['scripts/dev/check-login-workflow.mjs', 'scripts/test-login-validation.mjs', '.husky/pre-push'].includes(file)) return true;
  return file === 'scripts/dev/run-validation.js' || file === 'scripts/dev/validation-plan.mjs' || file === 'scripts/dev/assess-validation.mjs' || file === 'scripts/lib/local-validation.mjs' || file === 'scripts/test-local-validation.mjs' || file === 'scripts/test-validation-runner.js' || file === 'scripts/candidate-build.js' || file.startsWith('scripts/lib/candidate-build-') || file.startsWith('scripts/test-candidate-build-') || file === 'scripts/dev/worktree-closeout.js' || file.startsWith('scripts/lib/worktree-closeout') || file === 'scripts/test-worktree-closeout.js';
}
function isWorkstationOrRelease(file) {
  if (['scripts/lib/terminal-shutdown-process.js', 'scripts/test-terminal-shutdown-process.js'].includes(file)) return true;
  return file.startsWith('cli/assets/workstation/') || file.startsWith('scripts/release/') || file.startsWith('scripts/vm/') || file.startsWith('scripts/test-workstation-') || file.startsWith('scripts/smoke-install-workstation-') || file === 'cli/src/install.rs' || file === 'cli/src/workstation_install.rs' || file.startsWith('cli/src/workstation_install/') || file === 'scripts/test-fresh-workstation-vm-harness.js' || file === 'scripts/test-guacamole-postgres-durability.js' || file === 'scripts/test-rdp-guac-postgres-hardening.js' || file === 'scripts/test-rdp-guac-route-specific-user-sync.js' || file === 'CHANGELOG.md' || file === '.github/workflows/release.yml';
}
export const nativeTabExpiryFixtures = new Set(['scripts/test-native-tab-expiry.sh', 'scripts/fixtures/native-tab-expiry-owner.py']);
const serviceSmokeFixtures = new Set([
  'scripts/ci/sqlite-maintenance.py',
  'scripts/ci/sqlite-migration.py',
  'scripts/ci/sqlite-qualification.sh',
  'scripts/ci/sqlite-recovery.py',
  'scripts/ci/sqlite-recovery.sh',
  'scripts/smoke-service-collections-no-launch.js',
  'scripts/smoke-utils.js',
  'scripts/smoke-service-contracts-no-launch.js',
  'scripts/smoke-mcp-read-no-launch.js',
  'scripts/smoke-service-profile-sources.js',
  'scripts/smoke-service-site-policy-sources.js',
  'scripts/smoke-service-incident-summary-http.js',
  'scripts/smoke-service-incident-summary-mcp.js',
]);

function isRustSource(file) { return serviceSmokeFixtures.has(file) || nativeTabExpiryFixtures.has(file) || file.startsWith('cli/src/') || file.startsWith('cli/tests/') || file.startsWith('crates/'); }
function isServiceSmokeSurface(file) {
  return serviceSmokeFixtures.has(file) || file.startsWith('cli/src/native/service_') || file.startsWith('cli/src/native/mcp') || file === 'cli/src/native/stream/http.rs' || file === 'cli/src/mcp.rs';
}
function isClassifierOrWorkflow(file) { return file === 'scripts/test-cdp-crate-architecture.js' || file === 'scripts/test-lease-authority-crate-architecture.js' || file === 'package.json' || file === 'scripts/lib/validation-selection.js' || file === 'scripts/test-validation-selection.js' || file === 'scripts/test-validation-selector-cli.js' || file === 'scripts/dev/select-validation.js' || file.startsWith('.github/workflows/'); }
function isMaterialDependencyOrToolchain(file) {
  return new Set(['pnpm-lock.yaml', 'package-lock.json', 'yarn.lock', 'Cargo.lock', 'Cargo.toml', 'cli/Cargo.toml', 'rust-toolchain', 'rust-toolchain.toml']).has(file) || /^crates\/[^/]+\/Cargo\.toml$/.test(file) || file.startsWith('.cargo/') || file.startsWith('.github/actions/');
}

function rustCompartmentsFor(files) {
  const compartments = new Set();
  for (const file of files) {
    if (file.startsWith('crates/agent-browser-candidate/')) compartments.add('candidate');
    else if (file.startsWith('crates/agent-browser-cdp/')) compartments.add('transport');
    else if (file.startsWith('crates/agent-browser-challenge-control/')) compartments.add('challenge-control');
    else if (file.startsWith('crates/agent-browser-desktop-services/')) compartments.add('desktop-services');
    else if (file.startsWith('crates/agent-browser-lease-authority/')) compartments.add('lease-authority');
    else if (file.startsWith('crates/')) return allRustCompartments();
    if (file.startsWith('cli/src/candidate')) compartments.add('candidate');
    if (file.includes('challenge_control')) compartments.add('challenge-control');
    if (file === 'cli/src/workstation_install.rs' || file.startsWith('cli/src/workstation_install/')) compartments.add('cli-workstation');
    else if (serviceSmokeFixtures.has(file) || file.startsWith('cli/src/native/')) compartments.add('cli-native');
    else if (file.startsWith('cli/tests/')) compartments.add('cli-integration');
    else if (file.startsWith('cli/src/')) compartments.add('cli-core');
  }
  return [...compartments];
}

function allRustCompartments() { return ['candidate', 'challenge-control', 'cli-core', 'cli-integration', 'cli-native', 'cli-workstation', 'desktop-services', 'lease-authority', 'transport']; }

/** Existing Auth owner composition, including test-only inputs. */
export function isAuthCompositionSurface(file) {
  if (file === 'scripts/test-enrolled-auth-helper.js' || file === 'scripts/enrolled-auth-helper-types.ts') return true;
  return /^(?:packages\/client\/src\/(?:owner-|hosted-auth-helper|login-playbook|playbooks)|scripts\/(?:test-owner-|test-installed-owner-auth|test-standalone-auth-bootstrap|test-hosted-auth-helper|test-hosted-credential-follow|test-auth-composition-preflight)|scripts\/fixtures\/owner-|scripts\/lib\/auth-composition-preflight|scripts\/dev\/run-owner-auth-source)/.test(file);
}


export function isAuthenticationSkillSurface(file) {
  return file.startsWith('skills/agent-browser-auth/') ||
    file.startsWith('skills/agent-browser-auth-') ||
    ['scripts/test-authentication-skills.mjs', 'scripts/test-google-cli-read.mjs',
      'scripts/test-canva-access.mjs', 'skills/agent-browser/scripts/canva-access.mjs',
      'scripts/test-isu-illiad.mjs', 'scripts/verify-isu-illiad.mjs',
      'packages/client/src/provider-access.js', 'packages/client/src/provider-access.d.ts'].includes(file);
}
