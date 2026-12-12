# CDP restart persistence repair

Product lane: PL-BUGFIX
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/917
Pull request: https://github.com/CochranResearchGroup/agent-browser/pull/918
Branch: fix/cdp-mode-save-failure
State: OPEN, installed live CDP Off/On/Off qualified; Native handoff readiness remains blocked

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
sequential fresh-fixture round trips. Initial diagnosis used three cycles and one
recovery attempt. Installed qualification reconciled and relaunched the same
retained operation, then completed cycle 4 Off/On and the Off leg of cycle 5.
No further cycles ran. Preserve the original failed operation history, recovered
operator browser, all peers and the one existing synthetic profile. No original
profile operation, profile copy, second fixture, production contention, broad debug
logging, broad process cleanup, hosted CI or formal release is in scope.

## Acceptance boundaries

- Source regression: red twice, green after the transaction change. Cleaned
  store suite passed 27/27. Rustfmt, strict workspace Clippy, policy wiring and
  changed documentation links pass. These are focused local checks, not the
  comprehensive Rust suite or hosted CI.
- Installed repair: source `3ad28524cc462936953f3059f23c04014643b9be`,
  binary `acdc342e3b8ad3c19df8f376393dd0ed796afcccd35c42463dc2426042838dc4`.
  The supported preserving installation completed ready. Post-commit install
  doctor passes. Temporary diagnostics are absent from the installed repair.
- Synthetic workflow: the retained failed operation reconciled exact absence
  and explicitly relaunched successfully on attempt three. On that same live
  task/profile, cycle 4 Off, cycle 4 On and cycle 5 Off each completed with one
  launch attempt. Each old process exited, exactly one replacement root remained,
  and live command-line posture matched the mode. During On, the actual CDP
  version endpoint answered with a websocket endpoint. No second fixture or
  original profile was used. No cycle 5 On or cycle 6 was run.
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

## Installed live qualification and remaining gap

The operator confirmed the actual live mode qualification as the task. The sealed
production-shaped candidate passed its supported installation review and was
installed through the preserving transaction. A doctor run issued before that
transaction completed failed during convergence; the retained post-commit doctor
passes. Source checks remain valid because executable inputs did not change.

The live CDP Off, On, Off sequence passed on the existing synthetic task. This
qualifies the repaired SQLite restart path, not original-user-profile acceptance.

Resolving the existing Native handoff afterward returned
`browser_handoff_reconstruction_custody_unconfirmed`. No replacement handoff was
minted, no custody fence was weakened and no viewer readiness is claimed. This is
an observed unresolved handoff gap; its cause and relationship to the SQLite
repair are unqualified. Keep the PR draft rather than treating mode success as
full Native workflow acceptance. Inspect the retained failure before proposing
any additional browser cycle or source repair.

Supported task-scoped cleanup succeeded. A fresh OS read found no process using
the exact synthetic profile, while its persistent named-profile bytes remain.
All seven browser roots from the pre-repair baseline survived, including the
four specifically protected originals. A later transient root changed during
installation; its cause was not attributed and no broad cleanup was performed.
Raw process identities, original operations and runtime receipts remain private.
