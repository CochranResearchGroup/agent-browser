# Testing

## Unit tests

```bash
scripts/ci/rust-tests.sh
```

Runs the comprehensive provider-free Rust lane. The runner keeps every test
serial inside its process, gives every CLI process a disposable home and XDG
runtime tree, and partitions CLI tests into disjoint action, browser, service,
stream, other native, workstation, and remaining core compartments. Two
balanced lanes overlap through the existing Cargo admission wrapper. The
support lane then runs the Candidate, Challenge Control, Desktop Services,
Lease Authority, and CDP crates plus the CLI integration-test binaries.
First-failure logs remain separate and are printed before each compartment
result.

Use `scripts/ci/rust-tests.sh --focused <filter>` during implementation or to
re-run one failed invariant. Use `--compartment <name>` for `lease-authority`,
`candidate`, `challenge-control`, `desktop-services`, `transport`, `cli-native`, one of the narrower `cli-native-*` groups, `cli-workstation`,
`cli-core`, or `cli-integration`, and `--list-compartments` for machine-readable
discovery. The runner defaults
`RUST_MIN_STACK` to 16 MiB so state-heavy async fixtures do not require
per-test source wrapping. Override it only through
`RUST_TEST_STACK_SIZE_BYTES` when measuring a reviewed test-stack change.

On Linux, the comprehensive runner, `--compartment cli-workstation`, and
focused filters that select dashboard-dependent current-installation tests
require a built export under `packages/dashboard/out`. The runner checks
for a nonempty `index.html` and JavaScript under `_next/static`. Cargo's
placeholder page cannot satisfy the check, even beside stale JavaScript.
If setup is incomplete, the runner prints `dashboard_test_setup_required`
and exits with status 78 before invoking Cargo. Run `pnpm build:dashboard`
from the checkout and retry the same test command. Focused filters that
exclude these tests can still run with the Rust-only fallback.

On WSL, every Cargo command that can compile code must run through
`scripts/ci/cargo-safe.sh`. The wrapper admits up to two concurrent repository
Cargo invocations when current memory, swap, CPU, disk, and active claims can
preserve the configured host reserve. Low free swap is treated as current
pressure only when available memory cannot also cover the missing swap reserve;
stale swapped pages alone do not block admission. Each invocation defaults to
eight Cargo jobs and runs in a user-systemd scope with `MemoryHigh=20G`, `MemoryMax=24G`,
and `MemorySwapMax=4G`; all admitted scopes share an aggregate
`agent-browser-cargo.slice` capped at `MemoryHigh=28G`, `MemoryMax=32G`, and
`MemorySwapMax=4G`. It fails closed when the WSL user-systemd manager is
unavailable. Invoke compiling Cargo through that wrapper from WSL agent sessions.
Set `AGENT_BROWSER_CARGO_BUILD_JOBS` only when a particular build needs a
different bounded parallelism level. Invocation concurrency
and the number of build jobs inside each invocation are independent controls.
Capacity admission holds an exclusive
lock only while reconciling claims; Cargo does not hold that lock. A third
invocation waits with a typed pressure reason, and admission automatically
drops below two when current resources cannot preserve the reserve.
On native Linux CI runners, the wrapper skips WSL host admission and cgroups,
then executes Cargo with the configured build jobs and acceleration settings.
The wrapper automatically uses `sccache` and `mold` for native Linux builds
when those exact executables are available. Set `AGENT_BROWSER_CARGO_CACHE=off`
or `AGENT_BROWSER_CARGO_FAST_LINKER=off` for a deterministic opt-out. Run
`pnpm benchmark:cargo-build-jobs` for an isolated 4/6/8-job comparison. The
benchmark uses disposable target directories and never cleans the shared
target directory.

## Click cost and retained history

`node scripts/measure-click-history-cost.mjs` compares clicks on fresh and
history-heavy stores, in rotation, and reports elapsed time, CPU, bytes read,
bytes written and host load. It uses disposable homes, headless browsers and
synthetic history. Pin the binary, browser and StableTime client through the
environment variables listed at the top of the script. The default run takes
one to two minutes; use `AGENT_BROWSER_CLICK_COST_SAMPLES=20` for acceptance.

The `session_history_cost` Rust tests set the ceiling on whole-session reads and
writes for one click. Lower a ceiling when the count falls. Never raise it.

## End-to-end tests

```bash
scripts/ci/cargo-safe.sh test --manifest-path cli/Cargo.toml e2e -- --ignored --test-threads=1
```

Runs the ignored e2e suite that launches real headless Chrome instances and exercises the full native daemon command pipeline. Requirements:

- Chrome must be installed
- Must run serially (`--test-threads=1`) to avoid Chrome instance contention
- Tests are `#[ignore]`'d so they don't run during normal `cargo test`
- E2E tests must not depend on or mutate the default runtime profile at `~/.agent-browser/runtime-profiles/default/user-data`. The CI job sets `AGENT_BROWSER_PROFILE` to a runner-local temp profile for the whole suite. Tests that need a dedicated profile should use `e2e_temp_profile()` and clean it up.

The e2e tests live in `cli/src/native/e2e_tests.rs` and cover: launch/close, navigation, snapshots, screenshots, form interaction, cookies, storage, tabs, element queries, viewport/emulation, domain filtering, diff, state management, error handling, and Phase 8 commands.

## CI cadence

GitHub CI is temporarily disabled by explicit operator direction. The dormant
workflow is retained as `.github/workflows/ci.yml.disabled`; there is no active
`.github/workflows/ci.yml`, automatic trigger, schedule, or manual CI dispatch.
Re-enable or dispatch CI only with new maintainer direction.

When re-enabled, pull requests use the versioned changed-surface classifier and
selected Documentation, Version Sync, Dashboard, Service Client, Repository
Tooling, Rust Quality, affected Rust compartments, and Workstation Fixtures
jobs. The stable
`Presubmit` aggregate fails when a selected job is skipped, cancelled, or
failed, and records the tier, exclusions, elapsed time, and observed runner
minutes without describing the selected lane as comprehensive. Unknown paths
and changes to dependencies, toolchains, the classifier, or the workflow fail
safe to the broad ordinary presubmit. The dormant workflow has no `main` push
trigger, schedule, manual dispatch, commit-message escape hatch, comprehensive
Rust job, or slow platform matrix. Pull-request concurrency cancels an older
run when a newer head for the same pull request starts. Issue #164 owns live
enforcement of `Presubmit` if CI resumes.

Documentation and governance-only changes run patch hygiene, policy and
planning audits, changed-link validation, and the docs build without
application suites. Service Client runs
`pnpm test:browser-capability-registry-draft` and `pnpm test:service-client`,
which check the draft browser capability registry sample, generated service
client files, JavaScript type coverage, service request helper contracts,
service observability helper contracts, managed-profile flow contracts, and
the no-launch service-client example broker-first contract without launching
Chrome. Repository Tooling runs `pnpm test:repository-tooling` for the
provider-free candidate-build and worktree-closeout contracts without building
Rust or launching Chrome. Dashboard action-surface changes should run
`pnpm test:dashboard-inspector-actions` so the Service right-pane inspector
keeps selected-record state separate from mutable incident and job actions.
Rust Quality runs Linux format and clippy before selected Rust compartments, so
style or lint failures fail fast. `scripts/ci/rust-tests.sh --compartment`
keeps each compartment serial inside its process and gives every CLI
compartment a disposable home and XDG runtime tree; at most two disjoint
lanes overlap through Cargo admission. CLI compartments run serially in one
lane so Cargo cannot replace a running shared `agent-browser` test executable;
independent crate compartments run serially in the other lane. When a service-owned Rust surface
is selected, the Rust job then builds one exact-head debug CLI and pins every
command-based no-launch smoke to that binary. Unrelated focused Rust changes
skip that service smoke bundle. `scripts/ci/rust-tests.sh` without a
compartment remains a local comprehensive provider-free command, not a GitHub
CI route. Service request action changes
must keep `cli/src/native/service_contracts.rs` `SERVICE_REQUEST_ACTIONS`,
`docs/dev/contracts/service-request.v1.schema.json`, MCP `service_request`,
HTTP `/api/service/request`, and generated `@agent-browser/client` helpers
aligned; the selected parity, client, and service-Rust gates include no-launch guards for
that invariant. The selected service-Rust path also runs the no-launch service contract metadata
smoke, no-launch MCP resource-read smoke, no-launch profile-source smoke,
no-launch site-policy source smoke, and no-launch HTTP and MCP incident-summary
smokes after the Rust suite, so the service contracts, MCP read resources,
effective profile and site-policy provenance, and grouped incident summary
contracts stay covered without starting Chrome. Set `CARGO_TEST_PROFILE=ci`
when intentionally validating the optimized CI profile locally.

The path-filtered Lease Authority matrix is also disabled and retained as
`.github/workflows/lease-authority.yml.disabled`. When explicitly re-enabled,
its non-fail-fast matrix runs the `agent-browser-lease-authority` package
directly on Linux, macOS ARM, macOS x86, and Windows. Until then, withhold
target-platform CI evidence claims for the extracted crate.

At a completed repair batch, before merge readiness or governed runtime
effects, match validation to every touched surface since the batch baseline,
not only the final commit. Follow policy 0042 for intermediate custody commits
and reuse of passed gates. If any Rust source under
`cli/src/` or `crates/` changed in the current slice, run
`scripts/ci/cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check` and
`scripts/ci/cargo-safe.sh clippy --workspace --manifest-path Cargo.toml -- -D warnings`. If a service
schema, service model, output formatter, service contracts metadata, or
generated client changed, also run the focused Rust or client contract tests
for that surface. Recent CI failures were caused by skipping these gates after
Rust and contract-shape changes, then pushing follow-up docs or client commits
that could not fix the already-broken fast CI baseline.

Use `pnpm validation:select -- --base <ref>` to print recommended local checks
from changed file paths before push. The default base is `HEAD`, which is useful
for staged or uncommitted work. For a whole slice, pass the last known green
commit or another explicit base ref. Run `pnpm run test:validation-selection`
after changing the selector, CI workflow, aggregate verifier, documentation
link checker, economics receipt, or Rust compartment inventory.

Treat GitHub Actions babysitting as a separate task. Include active waiting, log
analysis, reruns, or further CI tuning only when the maintainer explicitly asks for
CI evaluation or release gating. For ordinary commits, it is acceptable to do
one lazy status check for a run that should already have completed, then report
the current state without waiting. If the run is still queued or in progress,
leave the run URL and move on unless the user asked for active monitoring.

## Linting and formatting

```bash
scripts/ci/cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check
scripts/ci/cargo-safe.sh clippy --workspace --manifest-path Cargo.toml
```
