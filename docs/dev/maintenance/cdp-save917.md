# CDP restart persistence repair

Product lane: PL-BUGFIX
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/917
Pull request: https://github.com/CochranResearchGroup/agent-browser/pull/918
Branch: fix/cdp-mode-save-failure
State: OPEN, real SQLite regression repaired; source qualified; installed repair and consumer acceptance pending

## Failure and causal qualification

The reported CDP-free to CDP restart closes its original browser, then stalls at
`launch_dispatched` with `browser_runtime_document_save_failed`. Recovery alone
was explicitly rejected as completion. The bounded installed workflow reproduced
the symptom on round trip three using one empty named profile and `about:blank`.
A same-operation relaunch reproduced the save failure again. The temporary private
numeric sink captured `other_document_upsert`, SQLite primary 5 and extended 5
(SQLITE_BUSY, not BUSY_SNAPSHOT). Runtime identities and raw receipts stay private.

The real `compare_and_save_profile_catalog` method began a deferred transaction,
read the catalog and then attempted an upsert. A second WAL connection can acquire
write intent after that read, preventing the transaction from upgrading to a
writer despite its configured five-second busy timeout. The method runs before
the mode owner launches the replacement process, explaining why this save failure
can leave no replacement. The exact production peer holding the writer lock was
not identified; no production contention was injected.

The deterministic regression calls this actual method with a temporary WAL
database and a real peer connection. An authorizer barrier attempts to admit the
peer writer at INSERT preparation, after the catalog read. It checks that the
barrier ran, the normal five-second timeout is configured, an uncontended update
works, and a stale expected catalog cannot overwrite the committed update.
Before the fix it failed twice with the captured primary 5/extended 5 signature;
the test bodies took 0.16s and 0.14s. Acquiring write intent before the read made the
same regression pass in 0.06s. These are test-body observations, not trusted
production timing claims.

## Repair and bounds

Use an immediate transaction for this catalog compare-and-save only. Keep the
existing timeout, equality check, conflict classification, upsert and commit.
A competing writer must now contend at transaction admission before the catalog
snapshot is read. This does not promise success when a peer exceeds the existing
lock timeout. Remove the temporary numeric sink and its three diagnostic-only
tests; preserve historical numeric evidence privately.

Own the real regression, smallest qualified repair, source checks and exact
candidate qualification. The existing diagnostic scope permits at most six
sequential fresh-fixture round trips; three cycles and one positively reconciled
recovery attempt have been used. Preserve the original failed operation, recovered
operator browser, all peers and the one existing synthetic profile. No original
profile operation, profile copy, second fixture, production contention, broad debug
logging, broad process cleanup, hosted CI or formal release is in scope.

## Acceptance boundaries

- Source regression: red twice, green after the transaction change. Cleaned
  store suite passed 27/27. Rustfmt, strict workspace Clippy, policy wiring and
  changed documentation links pass. These are focused local checks, not the
  comprehensive Rust suite or hosted CI.
- Installed repair: not yet built or installed. The current installed binary still
  contains the temporary diagnostic hook and has no behavioral fix.
- Synthetic workflow: remaining cycles have not run. Reconcile exact absence and
  explicitly relaunch the same retained operation before continuing at cycle 4.
  Stop on the first uncertain or failed result; do not reset operation IDs.
- Original consumer: no original-user-profile round trip was approved or performed.
  Synthetic success cannot establish its acceptance.

Keep PR 918 draft until the agreed source/runtime gates pass. Select only a source
and installation path authorized under current policy; a diagnostic installation
receipt alone does not grant a new production effect. Recheck exact installed
identity, active upgrade custody and protected process tokens before any effect.
Close only the synthetic task through supported browser close after acceptance,
then report exact process absence and retained profile residue separately.

## Local source validation

Validated the cleaned repair in an isolated test home using:

- `scripts/ci/rust-tests.sh` focused on `native::browser_session_store::tests::`:
  27 passed, zero failed.
- `scripts/ci/cargo-safe.sh fmt` across the workspace with check enabled: pass.
- `scripts/ci/cargo-safe.sh clippy` across the workspace with warnings denied: pass.
- `pnpm test:policy-wiring`: pass, including 11 policy contract cases.
- `pnpm test:documentation-links` against the slice base: pass.
- `git diff` patch hygiene check: pass.

The source slice base is `f665a67a02424fabecfeac5ed2d6df1150dec10b`.
No target-platform CI or original consumer acceptance is claimed.
