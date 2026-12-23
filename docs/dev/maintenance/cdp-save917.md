# CDP restart persistence repair

Product lane: PL-BUGFIX
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/917
Pull request: https://github.com/CochranResearchGroup/agent-browser/pull/918
Branch: fix/cdp-mode-save-failure
State: CLOSED, source integrated and installed synthetic Native Off/On/Off acceptance passed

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

The initial draft gate retained source and runtime acceptance together. For the
qualified Native follow-up, policy 0050 requires canonical source provenance
before production installation. After the sealed-binary installer fixture passes,
self-check and merge the source repair through PR 918 before installation. Keep
issue 917 open until the bounded live Native workflow passes; source integration
does not claim runtime acceptance. A diagnostic installation receipt alone does
not grant a new production effect. Recheck exact installed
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

## Native handoff diagnosis continuation

The operator invoked diagnosing-bugs for the remaining handoff refusal. Start
with a provider-free failing loop at the actual retained invitation owner,
real mode journal and published-process custody. Include a one-replacement
positive control and retained Off/On/Off history before changing production
behavior. Minimize the failure before ranking and probing causes. This initial
packet does not create a browser/profile, reopen the closed fixture, operate on
an original profile or spend another cycle. Live acceptance needs an explicit
in-bound fixture plan because the existing synthetic task was already closed.
Preserve every historical failure and the current installed repair.

## Qualified Native lineage cause and repair

The provider-free loop calls the actual retained invitation reconciliation owner
against real SQLite mode journals and current published process custody. A single
replacement succeeds. Three retained replacements failed in 0.89s; minimizing
to the two replacements of Off/On/Off still failed in 0.65s with
`browser_handoff_recovery_mapping_unrecorded`. This is the inner refusal that
sent the installed resolver into its refused reconstruction path.

The retained synthetic journal has nine completed operations, all nine frozen
handoff targets, and eight exact process-identity joins with unchanged logical
scope. The proof only recognized a direct original-to-current replacement. If
an invitation was not reopened between mode changes, no single operation joined
its original target to the current process despite the recorded chain.

Reconciliation now walks that chain backwards through exact recorded process
identities. Each edge retains logical task/profile/browser and desktop checks,
requested debugging posture, native observation and positive original absence.
The terminal process still requires actual current publication and live kernel
identity. Missing, pending, inconsistent, cyclic or ambiguous history cannot
invent a mapping. The control epoch and existing human/passive state are
preserved; ordinary recovery remains responsible when no mode replacement
addresses the current process.

The minimized regression now passes in 1.69s and all seven lineage tests pass.
They cover unopened invitations, explicit host takeover and returned passive
invitations, plus missing/pending history, changed intermediate kernel identity,
changed frozen target and ambiguous chains. The old single-replacement test had
an unrelated stale assumption that an invitation claimed human control. It failed
unchanged against pre-repair proof source. Its assertion now verifies preserved
control state; explicit host holds use the current takeover API. Historical
Native-pause fixture helpers are deliberately not used as current host claims.
No production control policy changed.

Final workspace Rustfmt and strict Clippy pass. Policy wiring, changed links,
Native handoff docs, the docs build and all five selected provider-free host,
VM-harness, Guacamole asset, PostgreSQL durability and route-user fixtures pass.
The earlier SQLite store27 qualification is retained: that source is unchanged.
The source-free installer fixture will pin the sealed candidate after its build.
The shared user-scoped skill already differs from the pre-slice repository guide;
those unrelated differences are retained rather than overwritten. All five
required repository guidance/help surfaces describe the repaired continuity.

## Bounded remaining live qualification

Use the same retained synthetic named profile and the same still-valid handoff.
Read-only authenticated owner inspection has passed; its last catalog mode is
CDP-free and its profile bytes remain. After exact candidate publication, source integration and
preserving installation, explicitly reopen that same closed-task handoff with
its existing profile. Never select a new profile. Require an Off baseline;
otherwise stop and revise the fixture before consuming another conversion.

Complete only the previously unused cycle 5 On and cycle 6 Off operations on the
reopened task. Keep the invitation unopened between those two changes so final
same-link resolution exercises the repaired chain. Verify current process,
profile/task continuity and actual debugging posture at each step. Then require
`operatorVisible.state=ready` from the original handoff. This remains within the
original six-round-trip ceiling and creates no second profile. Preserve exact
original outcomes; an uncertain effect is inspected, never blindly replayed.
Close the fixture only after this Native gate passes, and verify exact process
absence while reporting retained persistent bytes separately. Preserve all
original and peer browsers. No original-user-profile effect, hosted CI or formal
release is authorized by this qualification packet.

## Installed Native acceptance

PR 918 merged at `e0d71c4065a4859cb667651f3a223d7c94a319e8`.
Its sealed candidate source is `48d553ef23d366989df805f837196a2666ec87b7`,
binary SHA256 `c29e9fc1e56d01009eb5a9bacf2acd0c5ac4718a47d110e8a96cc57e69f1e972`.
Fresh canonical readback proved source ancestry and unchanged executable inputs;
the intervening change was only this maintenance document. The exact binary
passed the source-free installer fixture, including cleanup of two owned hosts
with zero residue. Supported preserving installation completed ready, the
post-commit doctor passed, and selected source and binary identities matched.

The same original durable handoff explicitly reopened the closed synthetic task
using its existing named profile. Live process and recorded posture proved an
Off baseline. Previously unused cycle 5 On and cycle 6 Off both completed on
their first launch attempt. Each old process exited and exactly one root remained
for the same task/profile. The On process exposed a responding CDP version endpoint;
the final process had no remote debugging flags and its recorded endpoint was empty.
No handoff resolution occurred between these two replacements.

Final ordinary resolution of the original handoff returned
`operatorVisible.state=ready`, scoped to the owned browser window. Its control
audit records `human_handoff_mode_replacement` with both completed operation IDs
in order. Baseline and pre-resolution control records were identical; final
resolution preserved epoch, human state, paused-read state and observation state.
This proves the repaired two-edge live recovery path. It does not claim human
frame delivery, physical input, or an original-user-profile round trip.

Supported task-scoped close then succeeded. Fresh state and OS readback found
no retained synthetic task and no process using its exact profile. Persistent
named-profile bytes remain. All seven pre-install browser process identities,
including the four protected originals, survived. The temporary authenticated
HTTP client exited and discarded its in-memory session; no cookies were saved.
Original failures and raw receipts remain in the private diagnostic store.

The original six-round-trip bound was respected. No second synthetic profile,
original-user-profile operation, broad process cleanup, hosted CI or formal
release ran. Source regression, installed repair and synthetic Native acceptance
are complete; original consumer acceptance remains a separate unperformed scope.
