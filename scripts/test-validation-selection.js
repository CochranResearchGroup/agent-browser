import assert from 'node:assert/strict';

import {
  VALIDATION_SELECTION_SCHEMA_VERSION,
  classifyValidationSelection,
  isAuthCompositionSurface,
} from './lib/validation-selection.js';

function selection(files, options) {
  return classifyValidationSelection(files, options);
}

for (const [file, job] of [
  ['scripts/lib/stable-time-launcher.sh', 'repositoryTooling'],
  ['scripts/test-rust-dashboard-prerequisite.js', 'repositoryTooling'],
  ['scripts/lib/terminal-shutdown-process.js', 'workstation'],
  ['scripts/test-terminal-shutdown-process.js', 'workstation'],
  ['scripts/test-native-checkbox-assistance.js', 'serviceClient'],
  ['scripts/test-native-saved-login.js', 'serviceClient'],
  ['scripts/test-authentication-skills.mjs', 'serviceClient'],
  ['scripts/test-google-cli-read.mjs', 'serviceClient'],
  ['scripts/test-canva-access.mjs', 'serviceClient'],
  ['skills/agent-browser/scripts/canva-access.mjs', 'serviceClient'],
  ['scripts/test-isu-illiad.mjs', 'serviceClient'],
  ['scripts/verify-isu-illiad.mjs', 'serviceClient'],
  ['scripts/smoke-service-incident-summary-http.js', 'serviceClient'],
  ['scripts/measure-command-latency.mjs', 'repositoryTooling'],
  ['scripts/measure-click-history-cost.mjs', 'repositoryTooling'],
  ['scripts/measure-desktop-custody-cost.mjs', 'repositoryTooling'],
  ['scripts/lib/synthetic-session-history.mjs', 'repositoryTooling'],
  ['scripts/lib/click-store-trace.mjs', 'repositoryTooling'],
  ['scripts/test-click-store-trace.mjs', 'repositoryTooling'],
  ['scripts/lib/viewer-input-presentation.js', 'serviceClient'],
  ['scripts/lib/p237_managed_operator_fixture.py', 'serviceClient'],
  ['scripts/lib/p904_mode_relaunch_fixture.py', 'serviceClient'],
  ['scripts/test-p237-compact-live.cjs', 'serviceClient'],
  ['scripts/lib/fixture-admission-store.py', 'serviceClient'],
  ['scripts/lib/fixture-handoff-admission.js', 'serviceClient'],
  ['scripts/lib/fixture-reply-loss.js', 'serviceClient'],
  ['scripts/smoke-task-operation-recovery.mjs', 'serviceClient'],
  ['scripts/test-host-browser-guidance.mjs', 'serviceClient'],
  ['scripts/smoke-hosted-browser-attachment.mjs', 'serviceClient'],
  ['scripts/smoke-hosted-browser-restart-runner.mjs', 'serviceClient'],
  ['scripts/smoke-mcp-manual-login.py', 'serviceClient'],
  ['scripts/smoke-mcp-workflow-download.js', 'serviceClient'],
  ['scripts/smoke-siteguide-verification.js', 'serviceClient'],
  ['scripts/test-mcp-task-routing.py', 'serviceClient'],
  ['scripts/test-viewer-input-presentation.mjs', 'serviceClient'],
  ['scripts/smoke-matched-viewer-input.js', 'serviceClient'],
  ['scripts/viewer-x11-pixel-observer.py', 'serviceClient'],
]) {
  const classified = selection([file]);
  assert.deepEqual(classified.unknownFiles, [], `${file}: publication has declared coverage`);
  assert.equal(classified.jobs[job], true, `${file}: owning validation lane selected`);
}

for (const file of [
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
]) {
  const selected = selection([file]);
  assert.deepEqual(selected.unknownFiles, [], file);
  assert.equal(selected.jobs.serviceClient, true, file);
  assert.equal(selected.jobs.rust, true, file);
  assert.equal(selected.serviceSmokes, true, file);
  assert.ok(selected.rustCompartments.includes('cli-native'), file);
}

function expectSelection(name, files, expected) {
  const actual = selection(files, expected.options);
  assert.equal(actual.schemaVersion, VALIDATION_SELECTION_SCHEMA_VERSION, `${name}: schema version`);
  assert.deepEqual(actual.changedFiles, [...new Set(files)].sort(), `${name}: changed files`);
  assert.equal(actual.tier, expected.tier, `${name}: tier`);
  assert.equal(Object.hasOwn(actual.jobs, 'comprehensive'), false, `${name}: comprehensive CI job absent`);
  for (const [job, value] of Object.entries(expected.jobs)) {
    assert.equal(actual.jobs[job], value, `${name}: jobs.${job}`);
  }
  if (expected.compartments) {
    assert.deepEqual(actual.rustCompartments, expected.compartments, `${name}: rust compartments`);
  }
  if (Object.hasOwn(expected, 'serviceSmokes')) {
    assert.equal(actual.serviceSmokes, expected.serviceSmokes, `${name}: service smokes`);
  }
  assert.ok(Array.isArray(actual.matchedSurfaces), `${name}: matched surfaces`);
  assert.ok(Array.isArray(actual.unknownFiles), `${name}: unknown files`);
  assert.ok(Array.isArray(actual.exclusions), `${name}: exclusions`);
  assert.ok(Array.isArray(actual.reasons), `${name}: reasons`);
}

expectSelection('docs and governance only', [
  'agent-surface.json',
  'docs/dev/policies/0042-code-testing-discipline.md',
  'docs/src/app/guides/validation/page.mdx',
  'ROADMAP.md',
  'RUNBOOK.md',
], {
  tier: 'docs',
  jobs: { docs: true, dashboard: false, serviceClient: false, workstation: false, rustQuality: false, rust: false },
});

expectSelection('dashboard only', ['packages/dashboard/src/components/service-panel.tsx'], {
  tier: 'dashboard',
  jobs: { docs: false, dashboard: true, serviceClient: false, workstation: false, rustQuality: false, rust: false },
});

expectSelection('service client only', ['packages/client/src/service-request.js'], {
  tier: 'service-client',
  jobs: { docs: false, dashboard: false, serviceClient: true, workstation: false, rustQuality: false, rust: false },
});

expectSelection('repository tooling only', [
  'scripts/lib/worktree-closeout.js',
  'scripts/test-worktree-closeout.js',
], {
  tier: 'repository-tooling',
  jobs: { docs: false, dashboard: false, serviceClient: false, repositoryTooling: true, workstation: false, rustQuality: false, rust: false },
});

expectSelection('workstation and release only', ['scripts/release/test-verify-release-assets.sh'], {
  tier: 'workstation',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: true, rustQuality: false, rust: false },
});

expectSelection('focused Rust compartment', ['crates/agent-browser-cdp/src/lib.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['transport'],
  serviceSmokes: false,
});

expectSelection('multiple known surfaces remain focused', [
  'docs/src/app/guides/validation/page.mdx',
  'packages/dashboard/src/components/service-panel.tsx',
], {
  tier: 'focused',
  jobs: { docs: true, dashboard: true, serviceClient: false, workstation: false, rustQuality: false, rust: false },
});

expectSelection('installer Rust selects workstation and focused Rust', ['cli/src/workstation_install.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: true, rustQuality: true, rust: true },
  compartments: ['cli-workstation'],
});

expectSelection('general installer Rust also selects workstation fixtures', ['cli/src/install.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: true, rustQuality: true, rust: true },
  compartments: ['cli-core'],
});

expectSelection('CLI candidate adapter selects kernel and CLI tests', ['cli/src/candidate_coordination.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['candidate', 'cli-core'],
});

expectSelection('native challenge adapter selects kernel and native tests', ['cli/src/native/challenge_control_action.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['challenge-control', 'cli-native'],
});

expectSelection('service contract Rust selects service client and focused Rust', ['cli/src/native/service_contracts.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: true, workstation: false, rustQuality: true, rust: true },
  compartments: ['cli-native'],
  serviceSmokes: true,
});

expectSelection('service HTTP adapter selects no-launch service smokes', ['cli/src/native/stream/http.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['cli-native'],
  serviceSmokes: true,
});

expectSelection('all named Rust compartments are explicit', [
  'crates/agent-browser-candidate/src/lib.rs',
  'crates/agent-browser-desktop-services/src/lib.rs',
  'crates/agent-browser-lease-authority/src/lib.rs',
  'crates/agent-browser-cdp/src/lib.rs',
  'crates/agent-browser-challenge-control/src/lib.rs',
  'cli/src/commands.rs',
], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['candidate', 'challenge-control', 'cli-core', 'desktop-services', 'lease-authority', 'transport'],
});

expectSelection('unmapped Rust crate fails safe to every Rust compartment', ['crates/new-surface/src/lib.rs'], {
  tier: 'focused',
  jobs: { docs: false, dashboard: false, serviceClient: false, workstation: false, rustQuality: true, rust: true },
  compartments: ['candidate', 'challenge-control', 'cli-core', 'cli-integration', 'cli-native', 'cli-workstation', 'desktop-services', 'lease-authority', 'transport'],
});

expectSelection('unknown path fails safe to broad presubmit', ['third_party/new-unknown-surface.txt'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('classifier change fails safe to broad presubmit', ['scripts/lib/validation-selection.js'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('workflow change fails safe to broad presubmit', ['.github/workflows/ci.yml'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('package script change fails safe to broad presubmit', ['package.json'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('dependency metadata fails safe to broad presubmit', ['pnpm-lock.yaml'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('crate manifest fails safe to broad presubmit', ['crates/agent-browser-cdp/Cargo.toml'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

expectSelection('toolchain change fails safe to broad presubmit', ['rust-toolchain.toml'], {
  tier: 'broad',
  jobs: { docs: true, dashboard: true, serviceClient: true, workstation: true, rustQuality: true, rust: true },
});

console.log('validation selection behavioral fixtures passed');

expectSelection('local validation runner uses repository tooling lane', [
  'scripts/dev/run-validation.js',
  'scripts/test-validation-runner.js',
], {
  tier: 'repository-tooling',
  jobs: { repositoryTooling: true, rust: false, dashboard: false, workstation: false },
});

for (const file of ['scripts/test-enrolled-auth-helper.js', 'scripts/enrolled-auth-helper-types.ts']) {
  assert.equal(isAuthCompositionSurface(file), true, `${file}: enrolled helper coverage belongs to Auth composition`);
  expectSelection(`enrolled Auth helper fixture ${file}`, [file], {
    tier: 'service-client',
    jobs: { serviceClient: true, rust: false, workstation: false },
  });
}
assert.equal(isAuthCompositionSurface('scripts/test-enrolled-auth-helper-unrelated.js'), false);

for (const file of ['scripts/sanitizer/gateway.py', 'scripts/sanitizer/README.md', 'scripts/sanitizer/protected-client.mjs', 'scripts/sanitizer/coverage-matrix.md']) {
  assert.deepEqual(selection([file]).unknownFiles, []);
  assert.equal(selection([file]).jobs.serviceClient, true);
}
assert.deepEqual(selection(['scripts/sanitizer/unknown.bin']).unknownFiles, ['scripts/sanitizer/unknown.bin']);

for (const file of ['scripts/test-dashboard-sanitizer.cjs', 'scripts/test-dashboard-sanitizer-shield.cjs']) {
  assert.deepEqual(selection([file]).unknownFiles, []);
  assert.equal(selection([file]).jobs.dashboard, true);
}

const leaseArchitecture = selection(['scripts/test-lease-authority-crate-architecture.js']);
assert.deepEqual(leaseArchitecture.unknownFiles, []);
assert.equal(leaseArchitecture.tier, 'broad');
assert(leaseArchitecture.rustCompartments.includes('lease-authority'));

const cdpArchitecture = selection(['scripts/test-cdp-crate-architecture.js']);
assert.deepEqual(cdpArchitecture.unknownFiles, []);
assert.equal(cdpArchitecture.tier, 'broad');
assert(cdpArchitecture.rustCompartments.includes('transport'));
