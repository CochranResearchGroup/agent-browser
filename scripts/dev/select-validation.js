#!/usr/bin/env node

import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';

import { isAuthenticationSkillSurface, nativeTabExpiryFixtures, railRegressionChecks, classifyValidationSelection, isAuthCompositionSurface, isViewerInputPresentationSurface } from '../lib/validation-selection.js';

const args = process.argv.slice(2);
const baseArgIndex = args.findIndex((arg) => arg === '--base');
const headArgIndex = args.findIndex((arg) => arg === '--head');
const githubOutputArgIndex = args.findIndex((arg) => arg === '--github-output');
const json = args.includes('--json');
const ci = args.includes('--ci');
const base = baseArgIndex >= 0 ? args[baseArgIndex + 1] : defaultBase();
const head = headArgIndex >= 0 ? args[headArgIndex + 1] : 'HEAD';
const githubOutput = githubOutputArgIndex >= 0 ? args[githubOutputArgIndex + 1] : null;

if (args.includes('--qualification')) {
  console.error('--qualification is no longer supported; CI has no full-suite route');
  process.exit(2);
}
if (!base || !head || (githubOutputArgIndex >= 0 && !githubOutput)) {
  console.error('Missing value for --base, --head, or --github-output');
  process.exit(2);
}

const files = changedFiles(base, head, { includeWorktree: !ci });
const classified = classifyValidationSelection(files);
const unknownFiles = [...new Set(files.flatMap(file => classifyValidationSelection([file]).unknownFiles))].sort();
const selection = { ...classified, unknownFiles };
const recommendations = selectRecommendations(files, base);
const coverage = { complete: selection.unknownFiles.length === 0, gaps: selection.unknownFiles.map(file => ({file, reason: 'unknown_surface'})) };
const report = { base, head, ...selection, recommendations, coverage };

if (githubOutput) writeGithubOutputs(githubOutput, report);

if (json) {
  console.log(JSON.stringify(report, null, 2));
} else {
  printText(report);
}

function defaultBase() {
  return process.env.VALIDATION_BASE || 'HEAD';
}

function changedFiles(ref, headRef, { includeWorktree }) {
  const output = git(['diff', '--name-status', '-z', '--find-renames', `${ref}...${headRef}`]);
  const committed = parseNameStatus(output);
  if (!includeWorktree) return normalizedFiles(committed);
  const worktree = git(['diff', '--name-only']).trim();
  const staged = git(['diff', '--cached', '--name-only']).trim();
  const untracked = git(['ls-files', '--others', '--exclude-standard']).trim();
  return normalizedFiles([
    ...committed,
    ...(worktree ? worktree.split('\n') : []),
    ...(staged ? staged.split('\n') : []),
    ...(untracked ? untracked.split('\n') : []),
  ]);
}

function parseNameStatus(output) {
  const fields = output.split('\0').filter(Boolean);
  const files = [];
  for (let index = 0; index < fields.length;) {
    const status = fields[index++];
    if (/^[RC]/.test(status)) {
      files.push(fields[index++], fields[index++]);
    } else {
      files.push(fields[index++]);
    }
  }
  return files.filter(Boolean);
}

function normalizedFiles(files) {
  return [...new Set(files)]
    .filter(Boolean)
    .filter((file) => !file.startsWith('scripts/architecture/actions-inventory/target/'))
    .sort();
}

function writeGithubOutputs(path, report) {
  const outputs = {
    selection: JSON.stringify(report),
    tier: report.tier,
    docs: report.jobs.docs,
    version_sync: report.jobs.versionSync,
    rust_quality: report.jobs.rustQuality,
    rust: report.jobs.rust,
    dashboard: report.jobs.dashboard,
    service_client: report.jobs.serviceClient,
    repository_tooling: report.jobs.repositoryTooling,
    service_smokes: report.serviceSmokes,
    workstation: report.jobs.workstation,
    rust_compartments: JSON.stringify(report.rustCompartments),
    base: report.base,
    head: report.head,
  };
  appendFileSync(path, `${Object.entries(outputs).map(([key, value]) => `${key}=${value}`).join('\n')}\n`);
}

function git(args) {
  try {
    return execFileSync('git', args, { encoding: 'utf8' });
  } catch (error) {
    const stderr = error?.stderr ? String(error.stderr) : '';
    const message = stderr.trim() || error?.message || String(error);
    console.error(`git ${args.join(' ')} failed: ${message}`);
    process.exit(2);
  }
}

function selectRecommendations(files, base) {
  const checks = new Map();
  const add = (command, reason) => {
    if (!checks.has(command)) {
      checks.set(command, new Set());
    }
    checks.get(command).add(reason);
  };

  if (files.length === 0) {
    add('git diff --check', 'baseline hygiene check');
    return mapChecks(checks);
  }

  add('git diff --check', 'patch whitespace and conflict-marker hygiene');
  if (files.includes('scripts/test-click-store-trace.mjs')) add('node --test scripts/test-click-store-trace.mjs', 'store trace accounting changed');
  if (files.includes('scripts/test-host-browser-guidance.mjs')) add('pnpm test:host-browser-guidance', 'public MCP guidance changed, requires a pinned candidate');

  if (files.includes('package.json') && packageJsonFieldsChanged(base, dependencyMetadataFields())) {
    add('pnpm install --lockfile-only', 'package dependency metadata changed; verify lockfile stays current');
  }

  if ((files.includes('package.json') && packageJsonFieldsChanged(base, ['version'])) || files.includes('cli/Cargo.toml')) {
    add('pnpm version:sync', 'version metadata changed');
  }

  if (files.some(file => file === 'scripts/test-dashboard-sanitizer.cjs' ||
    file.endsWith('/sanitizer-shield.tsx') || file.endsWith('/compact-native-workspace.tsx'))) {
    add('node scripts/test-dashboard-sanitizer.cjs', 'selected operator status and shared editor access');
  }
  if (files.some(file => file === 'scripts/test-dashboard-sanitizer-shield.cjs' ||
    file.endsWith('/sanitizer-shield.tsx') || file.endsWith('/sanitizer-settings.tsx'))) {
    add('node scripts/test-dashboard-sanitizer-shield.cjs', 'persistent Sanitizer shield and settings');
  }
  if (files.some(file => file.startsWith('scripts/sanitizer/'))) {
    add('python3 -m unittest discover -s scripts/sanitizer', 'supervised session with Sanitizer, Chromium, Tesseract, P318_CLI and P319_CLI; report skipped tests');
  }

  if (files.some(isRustWorkspaceSurface)) {
    add('scripts/ci/cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check', 'Rust source or workspace manifest changed');
    add('scripts/ci/cargo-safe.sh clippy --workspace --manifest-path Cargo.toml -- -D warnings', 'Rust Quality CI gate');
  }

  if (files.some(isCdpCrateSurface)) {
    add('node scripts/test-cdp-crate-architecture.js', 'CDP crate ownership and CI coverage changed');
    add('scripts/ci/cargo-safe.sh test -p agent-browser-cdp --manifest-path Cargo.toml', 'CDP transport behavior changed');
  }

  if (files.some(isLeaseAuthorityCrateSurface)) {
    add('node scripts/test-lease-authority-crate-architecture.js', 'Lease-authority crate ownership and dependency direction changed');
    add('scripts/ci/cargo-safe.sh test -p agent-browser-lease-authority --manifest-path Cargo.toml', 'Lease-authority kernel behavior changed');
  }

  if (files.some(isDesktopServicesCrateSurface)) {
    add('pnpm test:desktop-services-crate-architecture', 'desktop-services ownership and dependency direction changed');
    add('scripts/ci/cargo-safe.sh test -p agent-browser-desktop-services --manifest-path Cargo.toml', 'desktop transaction services changed');
  }

  if (files.some(isCdpTabStreamingSurface)) {
    add(
      'pnpm test:service-cdp-tab-streaming-live',
      'CDP tab streaming route, stream, or dashboard surface changed',
    );
  }

  if (files.some(isRouteConfusionGateSurface)) {
    add(
      'pnpm test:route-confusion-gates',
      'route handoff parser, route-pool, profile-lock, dashboard proof, service-client, or live-gate surface changed',
    );
  }

  if (files.some(isWorkstationInstallerSurface)) {
    add(
      'pnpm test:workstation-install-fixture',
      'source-free workstation payload or installer behavior changed',
    );
    add(
      'pnpm test:workstation-host-provision',
      'workstation host provisioning or privilege boundary changed',
    );
    add(
      'pnpm test:fresh-workstation-vm-harness',
      'fresh workstation VM lifecycle harness changed',
    );
    add(
      'pnpm test:workstation-guacamole-assets',
      'embedded Guacamole workstation assets changed',
    );
    add(
      'pnpm test:guacamole-postgres-durability',
      'workstation PostgreSQL durability behavior changed',
    );
    add(
      'pnpm test:rdp-guac-route-specific-user-sync',
      'workstation route user projection changed',
    );
  }

  if (files.some(isReleaseVerificationSurface)) {
    add(
      'bash scripts/release/test-verify-release-assets.sh',
      'release asset, checksum, or changelog extraction behavior changed',
    );
  }

  const focusedRustTests = focusedRustTestCommands(files);
  if (focusedRustTests.length > 0) {
    for (const { command, reason } of focusedRustTests) {
      add(command, reason);
    }
  } else if (files.some((file) => file.startsWith('cli/src/'))) {
    add(
      'scripts/ci/rust-tests.sh --focused <focused-filter>',
      'Rust source changed; replace <focused-filter> with the touched module or contract test',
    );
  }

  if (files.some(isServiceContractSurface)) {
    add('pnpm test:service-api-mcp-parity', 'service API/MCP or service-request action surface changed');
    add('pnpm test:service-client-contract', 'generated service client contracts may drift');
    add('pnpm test:service-client-types', 'service client type coverage may drift');
  }

  if (files.some(file => [
    'scripts/lib/p47-viewer-client.js',
    'scripts/smoke-remote-headed-utils.js',
    'scripts/test-p47-viewer-client-separation.js',
  ].includes(file))) {
    add('pnpm test:p47-viewer-client-separation', 'viewer-client ownership or manifest discovery fixture changed');
  }

  if (files.some(isViewerInputPresentationSurface)) {
    add('pnpm exec node --test scripts/test-viewer-input-presentation.mjs',
      'paired viewer measurement or its display witness changed');
  }
  if (files.some(file => [
    'scripts/run-paired-native-viewer.py',
    'scripts/smoke-bound-viewer-outage.js',
    'scripts/smoke-mcp-workflow-handoff.js',
    'scripts/viewer-fixture-signals.py',
    'scripts/viewer-fixture-worker.py',
    'scripts/test-viewer-fixture-signals.py',
    'scripts/test-viewer-fixture-worker.py',
  ].includes(file))) {
    add('pnpm test:viewer-fixture-cleanup', 'paired viewer process ownership and cleanup changed');
  }

  if (files.includes('scripts/test-cross-seam-interlocks.js')) {
    add('pnpm test:cross-seam-interlocks', 'cross-seam service and dashboard routing fixture changed');
  }

  for (const [file, command, reason] of [
    ['scripts/test-dashboard-service-trace.js', 'pnpm test:dashboard-trace', 'dashboard service trace fixture changed'],
    ['scripts/test-dashboard-superuser-operator-agent.js', 'pnpm test:dashboard-superuser-operator-agent', 'dashboard operator launch fixture changed'],
    ['scripts/test-dashboard-workspace-nodes.js', 'pnpm test:dashboard-workspace-nodes', 'dashboard workspace navigator fixture changed'],
  ]) {
    if (files.includes(file)) add(command, reason);
  }

  if (files.some(isBrowserCapabilityRegistryDraftSurface)) {
    add(
      'pnpm test:browser-capability-registry-draft',
      'browser capability registry draft schema, sample, or validator changed',
    );
  }

  if (files.some(file => /auth-composition-preflight|run-owner-auth-source/.test(file))) {
    add('pnpm test:auth-composition-preflight', 'Auth aggregate preflight or its public regressions changed');
  }

  if (files.some(isAuthCompositionSurface)) {
    add('pnpm test:owner-auth-source', 'Auth owner implementation, fixture or composition changed');
    add('pnpm test:standalone-auth-bootstrap', 'Auth default verified bootstrap changed or is composed');
  }

  if (files.some(file => /^(?:docs\/|skills\/|README\.md$|ROADMAP\.md$|RUNBOOK.*\.md$|AGENTS\.md$|CONTEXT\.md$)/.test(file))) {
    add('pnpm test:policy-wiring', 'documentation or governance wiring changed');
    add(`pnpm test:documentation-links -- --base ${base}`, 'changed documentation link targets');
  }

  const broadLoginInputs = classifyValidationSelection(files).tier === 'broad';
  if (broadLoginInputs || files.some(isAuthenticationSkillSurface) || files.some(file => /^(?:packages\/client\/src\/login-(?:progress|discovery|recovery|verification|continuation|workflow)\.(?:js|d\.ts)|scripts\/test-login-(?:progress|discovery|recovery|verification|continuation|workflow)\.mjs)$/.test(file) || file === 'packages/client/src/hosted-auth-helper.js' || file === 'packages/client/src/hosted-auth-helper.d.ts')) {
    add('pnpm test:login-workflow', 'public login workflow contract changed');
  }
  if (broadLoginInputs || files.some(file => ['scripts/dev/check-login-workflow.mjs', 'scripts/test-login-validation.mjs', '.husky/pre-push'].includes(file))) {
    add('pnpm test:login-workflow-gate', 'local login publication gate changed');
  }

  if (files.some(isServiceClientSurface)) {
    add('pnpm test:service-client', 'service client package, examples, or generated helpers changed');
  }

  if (files.some(file => ['scripts/lib/terminal-shutdown-process.js', 'scripts/test-terminal-shutdown-process.js'].includes(file))) {
    add('node --test scripts/test-terminal-shutdown-process.js', 'terminal shutdown host exit verification changed');
  }

  if (files.some(file => ['scripts/lib/development-runtime.js', 'scripts/lib/stable-time-launcher.sh', 'scripts/test-development-runtime.js'].includes(file))) {
    add('pnpm test:development-runtime', 'development service installation or its fixture changed');
  }

  if (files.some(file => ['scripts/ci/rust-tests.sh', 'scripts/test-rust-dashboard-prerequisite.js'].includes(file))) {
    add('node --test scripts/test-rust-dashboard-prerequisite.js', 'Rust dashboard prerequisites changed');
  }
  if (files.some(isRepositoryToolingSurface)) {
    add('pnpm test:repository-tooling', 'candidate, worktree closeout or local validation tooling changed');
  }

  if (files.some(isServiceAttributionNoLaunchSurface)) {
    add(
      'pnpm test:service-collections-no-launch',
      'service effect attribution or label-optional collection reads changed',
    );
  }

  if (files.some((file) => file.startsWith('docs/src/app/') || file.startsWith('docs/src/components/') || file === 'docs/package.json')) {
    add('pnpm --dir docs build', 'docs site changed');
  }

  if (files.some(file => [
    'scripts/test-taught-guide-discovery.mjs',
    'cli/src/native/teaching_revisions.rs',
  ].includes(file))) {
    add('pnpm test:taught-guide-discovery', 'verify task-based guide discovery with a candidate binary and a local Ollama chat model');
  }

  if (files.some((file) => nativeTabExpiryFixtures.has(file) || file.includes("browser_session_runtime/native_tab") || file.endsWith("/chromium_tab_strip.py") || file.endsWith("/workspace_tab_expiry_tests.rs"))) {
    add("pnpm test:native-tab-expiry", "native tab retirement or its physical fixture changed");
  }

  for (const file of files) {
    const check = railRegressionChecks.get(file);
    if (check) add('pnpm ' + check, 'native rail or viewer regression fixture changed');
  }

  // Keep the real hook/cache seam selected even for test- or fixture-only changes.
  if (files.some((file) =>
    file === 'packages/dashboard/src/lib/dashboard-read-coordinator.ts' ||
    file === 'packages/dashboard/src/lib/dashboard-api.ts' ||
    file === 'packages/dashboard/src/lib/selected-workspace-context.ts' ||
    file === 'packages/dashboard/src/hooks/use-selected-workspace-context.ts' ||
    file === 'scripts/test-dashboard-read-coordinator.ts' ||
    file === 'scripts/test-dashboard-workspace-startup.cjs' ||
    file === 'scripts/test-dashboard-selected-workspace-context.js' ||
    file === 'scripts/fixtures/workspace-startup.tsx'
  )) {
    add('pnpm test:dashboard-read-coordinator', 'dashboard polling, shared cache or startup validation changed');
    add('pnpm test:dashboard-workspace-startup', 'mounted workspace startup verifies the real hook and shared cache');
    add('pnpm test:dashboard-selected-workspace-context', 'workspace startup or selected-context inputs changed');
  }

  if (files.some((file) => file.startsWith('packages/dashboard/') || file.startsWith('docs/src/components/dashboard/'))) {
    if (files.some((file) =>
      file.includes('view-stream') ||
      file === 'packages/dashboard/src/components/workspace-remote-viewport.tsx' ||
      file === 'packages/dashboard/src/components/service-panel.tsx'
    )) {
      add('pnpm test:dashboard-view-streams', 'dashboard view stream provider handling changed');
    }
    if (files.some(isDashboardBrowserRowActionSurface)) {
      add(
        'pnpm test:dashboard-browser-row-actions-render',
        'dashboard browser row action rendered titles changed',
      );
    }
    if (files.some((file) => file === 'packages/dashboard/src/components/service-panel.tsx' || file === 'packages/dashboard/src/app/globals.css')) {
      add('pnpm test:dashboard-browser-table', 'dashboard browser table filtering or visibility changed');
    }
    if (files.some((file) =>
      file === 'packages/dashboard/src/lib/service-workspaces.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-context.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-chat-packet.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-console.ts' ||
      file === 'scripts/test-dashboard-workspace-nodes.js' ||
      file === 'scripts/test-dashboard-selected-workspace-context.js' ||
      file === 'scripts/test-dashboard-selected-workspace-chat-packet.js' ||
      file === 'scripts/test-dashboard-selected-workspace-console.js'
    )) {
      add('pnpm test:dashboard-workspace-nodes', 'dashboard workspace navigator model changed');
      add('pnpm test:dashboard-selected-workspace-context', 'selected workspace context matching changed');
      add('pnpm test:dashboard-selected-workspace-chat-packet', 'selected workspace contextual chat packet changed');
      add('pnpm test:dashboard-selected-workspace-console', 'selected workspace Console evidence changed');
    }
    if (files.some((file) =>
      file === 'packages/dashboard/src/components/chat-panel.tsx' ||
      file === 'packages/dashboard/src/components/console-panel.tsx' ||
      file === 'packages/dashboard/src/lib/dashboard-api.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-chat-packet.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-console.ts' ||
      file === 'scripts/test-dashboard-contextual-chat.js'
    )) {
      add('pnpm test:dashboard-contextual-chat', 'dashboard contextual Chat Codex app-server surface changed');
    }
    if (files.some((file) =>
      file === 'packages/dashboard/src/lib/launcher-eligibility.ts' ||
      file === 'packages/dashboard/src/components/workspace-navigator.tsx' ||
      file === 'scripts/test-dashboard-launcher-eligibility.js'
    )) {
      add('pnpm test:dashboard-launcher-eligibility', 'dashboard launcher eligibility preview changed');
    }
    if (files.some((file) =>
      file === 'packages/dashboard/src/components/workspace-navigator.tsx' ||
      file === 'packages/dashboard/src/lib/service-workspaces.ts' ||
      file === 'packages/dashboard/src/lib/selected-workspace-context.ts' ||
      file === 'packages/dashboard/src/hooks/use-selected-workspace-context.ts' ||
      file === 'packages/dashboard/src/lib/workspace-url-selection.ts' ||
      file === 'packages/dashboard/src/components/workspace-selection-panel.tsx' ||
      file === 'packages/dashboard/src/components/workspace-remote-viewport.tsx' ||
      file === 'packages/dashboard/src/app/page.tsx' ||
      file === 'packages/dashboard/src/app/globals.css' ||
      file === 'scripts/test-dashboard-workspace-navigator.js'
    )) {
      add('pnpm test:dashboard-workspace-navigator', 'dashboard workspace navigator UI changed');
    }
    if (files.some((file) => file === 'packages/dashboard/src/components/service-panel.tsx' || file === 'packages/dashboard/src/app/page.tsx')) {
      add('pnpm test:dashboard-inspector-actions', 'dashboard service inspector action wiring changed');
    }
    if (files.includes('scripts/test-compact-native-workspace.cjs')) {
      add('pnpm test:compact-native-workspace', 'compact dashboard workspace fixture changed');
    }
    add('pnpm build:dashboard', 'dashboard package or dashboard UI changed');
    if (files.some(file => [
      'packages/dashboard/src/app/page.tsx',
      'packages/dashboard/src/components/known-desktop-viewport.tsx',
      'packages/dashboard/src/components/native-task-viewport.tsx',
      'packages/dashboard/src/components/native-desktop-frame.tsx',
      'packages/dashboard/src/lib/native-task-focus.ts',
      'packages/dashboard/scripts/test-known-desktop.mjs',
    ].includes(file))) {
      add('pnpm test:known-desktop', 'measure selection and first image with pending inventory and focus');
    }
    if (files.some(file => [
      'packages/dashboard/scripts/install-bootstrap-recovery.mjs',
      'packages/dashboard/scripts/test-bootstrap-recovery.mjs',
      'packages/dashboard/src/components/workspace-auth-gate.tsx',
      'packages/dashboard/package.json',
    ].includes(file))) {
      add('pnpm test:dashboard-bootstrap-recovery', 'verify startup script recovery against the built workspace pages');
    }
    add(
      'pnpm publish:local-dashboard -- --expect-marker <changed-ui-marker>',
      'operator-visible dashboard QA must rebuild the embedded binary, restart the user dashboard service, and prove port 4848 serves the change',
    );
  }

  if (files.some((file) => file === 'skills/agent-browser/SKILL.md')) {
    add('diff -q skills/agent-browser/SKILL.md /home/ecochran76/.codex/shared/skills/agent-browser/SKILL.md', 'repo and installed agent-browser skill must stay synced');
  }

  if (files.some((file) => file.startsWith('skills/agent-browser-service/'))) {
    add('uv run --with pyyaml python /home/ecochran76/.codex/shared/skills/.system/skill-creator/scripts/quick_validate.py skills/agent-browser-service', 'focused service-mode skill changed');
    add('diff -qr skills/agent-browser-service /home/ecochran76/.codex/shared/skills/agent-browser-service', 'repo and installed agent-browser-service skill must stay synced');
  }

  if (
    files.some(
      (file) =>
        file === 'AGENTS.md' ||
        file === 'README.md' ||
        file === 'skills/agent-browser/SKILL.md' ||
        file.startsWith('skills/agent-browser-service/') ||
        file === 'docs/src/app/remote-view/page.mdx' ||
        file === 'docs/src/lib/docs-navigation.ts',
    )
  ) {
    add('pnpm test:remote-view-handoff-docs', 'agent and operator remote-view handoff guidance changed');
  }

  if (files.some((file) => file === 'scripts/dev/select-validation.js' || file.startsWith('scripts/lib/validation-') || file.startsWith('scripts/test-validation-') || file.startsWith('.github/workflows/'))) {
    add('node scripts/dev/select-validation.js --base HEAD --json', 'validation selector or CI scripts changed');
  }
  if (files.some((file) =>
    file === '.github/workflows/ci.yml' ||
    file === 'package.json' ||
    file === 'scripts/ci/rust-tests.sh' ||
    file === 'scripts/dev/select-validation.js' ||
    file === 'scripts/check-documentation-links.js' ||
    file.startsWith('scripts/ci/report-validation-') ||
    file.startsWith('scripts/ci/verify-presubmit') ||
    file.startsWith('scripts/lib/presubmit-') ||
    file.startsWith('scripts/lib/validation-') ||
    file.startsWith('scripts/test-validation-') ||
    file === 'scripts/test-documentation-links.js' ||
    file === 'scripts/test-ci-workflow-contract.js'
  )) {
    add('pnpm run test:validation-selection', 'validation selection, aggregate, documentation, economics, or workflow contract changed');
  }

  return mapChecks(checks);
}

function isRustWorkspaceSurface(file) {
  return (
    file === 'Cargo.toml' ||
    file === 'Cargo.lock' ||
    file === 'cli/Cargo.toml' ||
    file === 'cli/build.rs' ||
    file.startsWith('cli/src/') ||
    file.startsWith('cli/tests/') ||
    file.startsWith('crates/')
  );
}

function isCdpCrateSurface(file) {
  return (
    file === 'Cargo.toml' ||
    file === 'Cargo.lock' ||
    file === 'cli/Cargo.toml' ||
    file === 'cli/build.rs' ||
    file === 'cli/src/native/cdp/mod.rs' ||
    file.startsWith('crates/agent-browser-cdp/') ||
    file === 'scripts/ci/rust-tests.sh' ||
    file === 'scripts/test-cdp-crate-architecture.js'
  );
}

function isLeaseAuthorityCrateSurface(file) {
  return (
    file === 'Cargo.toml' ||
    file === 'Cargo.lock' ||
    file === 'cli/Cargo.toml' ||
    file === 'cli/src/native/mod.rs' ||
    file === 'cli/src/native/service_lease_authority_adapter.rs' ||
    file === 'cli/src/native/service_lease_authority.rs' ||
    file.startsWith('cli/src/native/service_lease_authority/') ||
    file.startsWith('crates/agent-browser-lease-authority/') ||
    file === '.github/workflows/lease-authority.yml' ||
    file === 'scripts/ci/rust-tests.sh' ||
    file === 'scripts/test-lease-authority-crate-architecture.js'
  );
}

function isDesktopServicesCrateSurface(file) {
  return (
    file === 'Cargo.toml' ||
    file === 'Cargo.lock' ||
    file === 'cli/Cargo.toml' ||
    file === 'cli/src/native/desktop_interaction.rs' ||
    file === 'cli/src/native/desktop_control_coordinator.rs' ||
    file.startsWith('crates/agent-browser-desktop-services/') ||
    file === 'scripts/ci/rust-tests.sh' ||
    file === 'scripts/test-desktop-services-crate-architecture.js'
  );
}

function dependencyMetadataFields() {
  return [
    'dependencies',
    'devDependencies',
    'optionalDependencies',
    'peerDependencies',
    'packageManager',
    'pnpm',
  ];
}

function packageJsonFieldsChanged(base, fields) {
  const current = readJsonFile('package.json');
  const previous = readJsonFromGit(base, 'package.json');
  return fields.some((field) => JSON.stringify(current?.[field]) !== JSON.stringify(previous?.[field]));
}

function readJsonFile(path) {
  try {
    return JSON.parse(readFileSync(path, 'utf8'));
  } catch (error) {
    const message = error?.message || String(error);
    console.error(`Reading ${path} failed: ${message}`);
    process.exit(2);
  }
}

function readJsonFromGit(ref, path) {
  try {
    return JSON.parse(execFileSync('git', ['show', `${ref}:${path}`], { encoding: 'utf8' }));
  } catch (error) {
    const stderr = error?.stderr ? String(error.stderr) : '';
    const message = stderr.trim() || error?.message || String(error);
    console.error(`Reading ${path} from ${ref} failed: ${message}`);
    process.exit(2);
  }
}

function isServiceContractSurface(file) {
  return (
    file.startsWith('docs/dev/contracts/') ||
    file === 'cli/src/native/service_contracts.rs' ||
    file === 'cli/src/native/service_request.rs' ||
    file === 'cli/src/native/service_access.rs' ||
    file === 'cli/src/native/service_model.rs' ||
    file === 'cli/src/native/stream/http.rs' ||
    file.startsWith('cli/src/native/mcp') ||
    file.startsWith('scripts/generate-service-') ||
    file === 'scripts/check-service-api-mcp-parity.js'
  );
}

function isServiceClientSurface(file) {
  return (
    file.startsWith('packages/client/') ||
    file.startsWith('examples/service-client/') ||
    file.startsWith('scripts/test-service-') ||
    file === 'scripts/generate-service-request-client.js' ||
    file === 'scripts/generate-service-observability-client.js'
  );
}

function isRepositoryToolingSurface(file) {
  if (['scripts/dev/check-login-workflow.mjs', 'scripts/test-login-validation.mjs', '.husky/pre-push'].includes(file)) return true;
  return (
    file === 'scripts/dev/run-validation.js' || file === 'scripts/dev/validation-plan.mjs' || file === 'scripts/dev/assess-validation.mjs' || file === 'scripts/lib/local-validation.mjs' || file === 'scripts/test-local-validation.mjs' ||
    file === 'scripts/test-validation-runner.js' ||
    file === 'scripts/candidate-build.js' ||
    file.startsWith('scripts/lib/candidate-build-') ||
    file.startsWith('scripts/test-candidate-build-') ||
    file === 'scripts/dev/worktree-closeout.js' ||
    file.startsWith('scripts/lib/worktree-closeout') ||
    file === 'scripts/test-worktree-closeout.js'
  );
}

function isServiceAttributionNoLaunchSurface(file) {
  return (
    file === 'cli/src/native/service_request.rs' ||
    file === 'cli/src/native/stream/http.rs' ||
    file === 'cli/src/mcp.rs' ||
    file === 'scripts/smoke-service-collections-no-launch.js'
  );
}

function isBrowserCapabilityRegistryDraftSurface(file) {
  return (
    file === 'docs/dev/contracts/service-browser-capability-registry.v1.schema.json' ||
    file === 'docs/dev/contracts/examples/browser-capability-registry.sample.json' ||
    file === 'scripts/smoke-browser-capability-registry-draft.js'
  );
}

function isDashboardBrowserRowActionSurface(file) {
  return (
    file === 'packages/dashboard/src/components/service-panel.tsx' ||
    file === 'packages/dashboard/src/lib/service-browser-row-actions.ts' ||
    file === 'scripts/test-dashboard-browser-row-actions-render.js'
  );
}

function isCdpTabStreamingSurface(file) {
  return (
    file === 'cli/src/native/stream/mod.rs' ||
    file === 'cli/src/native/stream/cdp_loop.rs' ||
    file === 'cli/src/native/stream/websocket.rs' ||
    file === 'cli/src/native/actions.rs' ||
    file === 'packages/dashboard/src/lib/service-view-streams.ts' ||
    file === 'packages/dashboard/src/components/service-panel.tsx' ||
    file === 'scripts/smoke-service-cdp-tab-streaming-live.js'
  );
}

function isRouteConfusionGateSurface(file) {
  return (
    file === 'cli/src/commands.rs' ||
    file === 'cli/src/native/actions.rs' ||
    file === 'cli/src/native/cdp/chrome.rs' ||
    file === 'cli/src/native/remote_view.rs' ||
    file === 'scripts/audit-route-handoff.js' ||
    file === 'scripts/test-route-handoff-audit.js' ||
    file === 'scripts/test-route-confusion-gates.js' ||
    file === 'scripts/smoke-remote-view-open-live.js' ||
    file === 'packages/client/src/service-request.js' ||
    file === 'packages/client/src/service-request.generated.d.ts' ||
    file === 'scripts/test-service-request-client.js' ||
    file === 'packages/dashboard/src/lib/service-workspaces.ts' ||
    file === 'packages/dashboard/src/lib/service-view-streams.ts' ||
    file === 'packages/dashboard/src/lib/workspace-viewport-state.ts' ||
    file === 'scripts/test-dashboard-workspace-nodes.js' ||
    file === 'scripts/test-dashboard-view-streams.js'
  );
}

function isWorkstationInstallerSurface(file) {
  return (
    file.startsWith('cli/assets/workstation/') ||
    file === 'cli/src/flags.rs' ||
    file === 'cli/src/install.rs' ||
    file === 'cli/src/main.rs' ||
    file === 'cli/src/output.rs' ||
    file === 'cli/src/remote_view_doctor.rs' ||
    file === 'cli/src/workstation_install.rs' ||
    file === 'scripts/install-agent-browser-privileges.sh' ||
    file === 'scripts/libexec/agent-browser-privileged-helper' ||
    file === 'scripts/guacamole-postgres-durability.sh' ||
    file === 'scripts/ensure-rdp-guac-postgres.sh' ||
    file === 'scripts/inspect-rdp-route-displays.js' ||
    file === 'scripts/open-rdp-guac-route-displays.js' ||
    file === 'scripts/grant-rdp-route-display-access.sh' ||
    file === 'scripts/sync-rdp-guac-route-specific-user-pool.sh' ||
    file.startsWith('scripts/test-workstation-') ||
    file === 'scripts/test-fresh-workstation-vm-harness.js' ||
    file.startsWith('scripts/vm/') ||
    file.startsWith('scripts/smoke-install-workstation-') ||
    file === 'scripts/smoke-install-privileges-clean-fixture.sh' ||
    file === 'scripts/test-guacamole-postgres-durability.js' ||
    file === 'scripts/test-rdp-guac-postgres-hardening.js' ||
    file === 'scripts/test-rdp-guac-route-specific-user-sync.js'
  );
}

function isReleaseVerificationSurface(file) {
  return (
    file === '.github/workflows/release.yml' ||
    file === 'CHANGELOG.md' ||
    file === 'package.json' ||
    file.startsWith('scripts/release/')
  );
}

function focusedRustTestCommands(files) {
  const checks = [];
  const add = (command, reason) => {
    if (!checks.some((check) => check.command === command)) {
      checks.push({ command, reason });
    }
  };

  if (files.some(file => file.startsWith('cli/tests/'))) {
    add('scripts/ci/rust-tests.sh --compartment cli-integration', 'CLI Rust integration-test behavior changed');
  }

  for (const name of ['agent-browser-service-model', 'agent-browser-authentication-control', 'agent-browser-challenge-visual-adapter']) {
    if (files.some(file => file.startsWith(`crates/${name}/`))) {
      add(`scripts/ci/cargo-safe.sh test --manifest-path Cargo.toml -p ${name} -- --test-threads=1`, `${name} library behavior changed`);
    }
  }

  if (files.some((file) => file.startsWith('crates/agent-browser-candidate/'))) {
    add(
      'scripts/ci/rust-tests.sh --compartment candidate',
      'candidate orchestration kernel changed',
    );
  }

  if (files.some((file) => file.startsWith('crates/agent-browser-challenge-control/'))) {
    add(
      'scripts/ci/rust-tests.sh --compartment challenge-control',
      'challenge-control kernel changed',
    );
  }

  if (files.includes('cli/src/workstation_install.rs')) {
    add(
      'scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml workstation_install -- --nocapture',
      'workstation install, locking, manifest, or route projection behavior changed',
    );
  }

  if (files.includes('cli/src/install.rs')) {
    add(
      'scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml workstation_payload_status -- --nocapture',
      'workstation payload doctor provenance changed',
    );
  }

  if (files.includes('cli/src/native/service_model.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_model',
      'service model wire-shape and contract fixtures changed',
    );
  }

  if (files.includes('cli/src/native/service_access.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_access_plan',
      'access-plan decision model changed',
    );
  }

  if (files.includes('cli/src/native/service_health.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_health',
      'browser health, recovery, or launch event model changed',
    );
  }

  if (files.includes('cli/src/native/stream/mod.rs') || files.includes('cli/src/native/stream/cdp_loop.rs')) {
    add(
      'scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml set_cdp_session_id -- --nocapture',
      'stream server target switching or frame cache behavior changed',
    );
  }

  if (files.includes('cli/src/native/actions.rs')) {
    add(
      'scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml cdp_screencast_view_stream -- --nocapture',
      'service-owned CDP stream derivation changed',
    );
  }

  if (files.includes('cli/src/native/service_contracts.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_contracts',
      'service contract metadata changed',
    );
  }

  if (files.includes('cli/src/native/service_config.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_config',
      'service config mutation model changed',
    );
  }

  if (files.includes('cli/src/native/service_monitors.rs')) {
    add(
      'scripts/ci/rust-tests.sh --focused service_monitors',
      'service monitor state or run-due logic changed',
    );
  }

  return checks;
}

function mapChecks(checks) {
  return [...checks.entries()].map(([command, reasons]) => ({
    command,
    reasons: [...reasons].sort(),
  }));
}

function printText({ base, head, changedFiles: files, tier, exclusions, recommendations, coverage }) {
  if (!coverage.complete) console.log(`Unresolved coverage: ${coverage.gaps.map(gap => gap.file).join(', ')}`);
  console.log(`Validation base: ${base}`);
  console.log(`Validation head: ${head}`);
  console.log(`Validation tier: ${tier}`);
  console.log(`Changed files: ${files.length}`);
  for (const file of files) {
    console.log(`  ${file}`);
  }
  console.log('');
  console.log(`Excluded jobs: ${exclusions.join(', ') || 'none'}`);
  console.log('');
  console.log('Recommended checks:');
  for (const { command, reasons } of recommendations) {
    console.log(`  ${command}`);
    for (const reason of reasons) {
      console.log(`    reason: ${reason}`);
    }
  }
}
