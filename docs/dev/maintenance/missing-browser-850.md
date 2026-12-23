# Missing browser executable recovery

Product lane: PL-BUGFIX
Work item: #850
Branch: fix/missing-profile-executable
Baseline: 39dc094ebfa9de3ddee5c50b1f637343d53461bd
State: CLOSED (source validation)

## Outcome

A retained profile whose selected executable disappeared must offer an explicit installed-browser recovery, including current manifest-backed ChromiumQ, before creating uncertain launch custody. Keep profile bytes, retained task identity, peer work and earlier uncertain operations. Never silently switch browser families.

## Seams and bounds

1. Runtime process adapter preflight: detects a missing selected executable without starting a process. This does not establish profile compatibility or account access.
2. Managed recovery composition: local preflight rejection precedes launch custody and provider mutation. Existing custody remains intact.
3. Public build inspection: offers an executable command through the existing explicit remote-view open build selector, including ChromiumQ. Retained tasks use that owner recovery route rather than the offline-only selector.

Use one red-green slice at a time, existing Rust fixtures, strict workspace formatting and Clippy, relevant local contract/docs checks, then separate Standards and Spec reviews against the frozen baseline. No hosted CI, runtime installation, personal profile fixtures, or unrelated checkout cleanup. Native handoff target-change repair remains separate.

## Admission

The operator explicitly approved this isolated checkout after review of 45 registered checkouts, 37 present, 9 dirty and 8 missing. Existing checkout custody is unchanged. This lane is primary writer for missing-browser preflight, build inspection and their focused tests/docs; existing dirty source remains outside this checkout.

## Runtime preflight evidence

The first run failed fixture setup because its parent directory was absent; that is not product RED. After fixing setup, `AGENT_BROWSER_CARGO_CACHE=off scripts/ci/rust-tests.sh --focused missing_profile_browser_is_reported_before_launch_with_recovery_inspection` failed on `unwrap_err()` receiving `Ok(())`: the actual runtime admitted the removed per-profile executable. The original cache-enabled build stalled querying the compiler version; only this lane was restarted with caching disabled. No shared cache service was stopped. GREEN passed with one test. The test also accepts a valid replacement and checks preserved profile bytes.

## Retained recovery evidence

The added missing-executable case in `recovery_restores_peer_tabs_and_failed_restoration_keeps_unpublished_custody` was RED because recovery returned a launched browser despite the local preflight rejection. After checking preflight immediately after positive absence, `AGENT_BROWSER_CARGO_CACHE=off scripts/ci/cargo-safe.sh test -p agent-browser-service-model --test browser_handoff_recovery --test remote_view_browser_launch -- --test-threads=1` passed all 13 tests. The new case checks no pending launch claim and no provider/process effects.

## Final source checks

Code checkpoint: `4dd19606c9d76443f28b0aa75dfe9b7537e77376`, published as PR851.

- Full `agent-browser-service-model` suite:442 passed, 0 failed, 0 ignored.
- `scripts/ci/rust-tests.sh --focused native::browser_session_runtime::tests::`:38 passed, 0 failed, 8 existing real-Chrome tests ignored.
- `scripts/ci/rust-tests.sh --focused build_selection_tests`:8 passed, 0 failed.
- Workspace `cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check` and `cargo-safe.sh clippy --workspace --manifest-path Cargo.toml -- -D warnings`:passed. Cargo caching was disabled for this lane after the compiler-version query stalled.
- Policy wiring, changed documentation links and Remote View handoff documentation checks:passed. The docs site built with `pnpm --dir docs exec next build --webpack`; the final Linux scope wording passed the same build and documentation gates.

The broader runtime gate first exposed a synthetic launcher that counted version probes as profile launches. Its explicit version-query branch corrects only the fixture; all original startup isolation and peer assertions remain. No baseline-binary execution is claimed for that source-causal finding.

Installer fixture setup first selected an unrelated fallback binary, then correctly rejected a source-built binary without embedded dashboard assets. Building the dashboard and recompiling supplied complete source-built bytes. To bound fixture sealing cost, the589MiB debug binary was copied and stripped of debug sections. Its code and embedded-data sections compare identical. The 169 MiB fixture copy has SHA256 `8952fca7063a4e250d63e5eb053b6db087d001ae10b5e03031c025c02cdf25ef`. The original slow disposable invocation was cancelled through an exact pidfd-bound child and its finally cleanup reported zero runtime-host residue; its interrupted planned transaction is not a product-failure or passing receipt. The complete fixture passed against the stripped copy and retired two exact owned runtime hosts with zero residue. This is test qualification, not a production-promotable candidate.

Passed behavior checks are reused only for unchanged Rust logic and fixtures. Building existing dashboard assets changes the installer fixture payload; it does not change the tested missing-executable logic. No hosted CI or production installation ran, and installed shared guidance was not overwritten.

The complete source-pinned installer fixture, workstation host-provision fixture, fresh-workstation VM harness, workstation assets, PostgreSQL durability and route-user synchronization checks all passed. The fixture binary retains the same code and embedded-data sections as the complete source-built debug binary; debug sections were removed for validation cost only.

## Review and disposition

[Standards and Spec review](missing-browser-850-review.md) is complete with one corrected fixture portability finding and no unresolved blockers. PR851 integrates the bounded source outcome. The merge and checkout closeout are read back separately; neither source acceptance nor fixture installation grants production deployment authority. The installed shared skill and production runtime remain unchanged by this source slice.
