# Missing browser executable recovery

Product lane: PL-BUGFIX
Work item: #850
Branch: fix/missing-profile-executable
Baseline: 39dc094ebfa9de3ddee5c50b1f637343d53461bd
State: IN_PROGRESS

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
