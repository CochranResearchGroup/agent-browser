# Reapply an accepted workstation generation

Product lane: PL-BUGFIX

Issue #773 covers a preserving apply that rejected an already selected runtime
only after staging began. Rollback could then stop a healthy dashboard.

Under the installer writer lock, verify the selected payload and its original
acceptance evidence before staging. Return the accepted transaction on an exact
match. With the same executable and changed settings, report a plan without
applying it. Check live health separately with install doctor. Keep explicit
full shutdown and historical transaction recovery independent.

The existing installer regression reproduced two transactions after a second
identical apply. The repair retains one. Its isolated fixture must preserve the
selection and receipt, leave the runtime host, dashboard and browser identities
unchanged, and distinguish a real executable upgrade from a configuration plan.
No production installation is part of this work.

## PR #1005 qualification

These focused Linux checks used disposable roots. The isolated binary was built
on `986e228f6` with the installer and fixture changes later committed in
`c0c81ac43`. The two files matched that commit byte for byte. The stripped
debug CLI had SHA-256
`2704f1f10f8aa47c7f763721178d51b0f9732e6ae54908a0d45bc6ce54923a98`.
It predates the integrated help and dashboard changes.

- `scripts/ci/rust-tests.sh --focused reviewed_candidate_apply_reaches_isolated_acceptance`
  reproduced the duplicate transaction. The first repair build stalled in
  the compiler cache and exited 143 with no tests run. With the cache disabled,
  the regression and historical same-generation recovery case passed.
- `node scripts/test-workstation-install-fixture.js` on the preliminary
  unstripped binary reached its 480-second limit. Exact cleanup retired both
  fixture hosts. With `AGENT_BROWSER_FIXTURE_BIN` pointing to the stripped CLI,
  the completed fixture passed the configuration plan, distinct-executable
  upgrade and rollback cases. It left no host processes.
- A separate loopback process check initially timed out or failed a profile
  ownership assertion before reapply. The harness reconciled the slow open
  against its isolated owner and closed that task. The corrected check matched
  the profile lock and each process by PID, start time and executable.
  Reapplying returned the original receipt byte for byte. The runtime host,
  dashboard and Chrome remained the same, and the task continued. A changed
  port produced a plan. All three processes were absent after cleanup.
- On integrated source `c0c81ac43`,
  `scripts/ci/rust-tests.sh --focused workstation_install` passed all 215
  selected tests. Workspace format and strict Clippy passed. The subsequent
  merge added only the independent checkbox test and catalog status, leaving
  installer inputs unchanged. The active planning audit retained five baseline
  findings in plans 0296 and 0303.

These results cover the PR #1005 behavior. They establish no production
deployment or live health for a later executable.

## Post-closure findings and focused verification

At `c6fd329f5`, receipt reuse requires a matching reviewed candidate ID and
artifact seal. A configuration plan shows both proposed ports and states that
nothing changed. An identical reapply reports the accepted transaction.
Contention still records a separate blocked attempt before classification.

The focused `reviewed_candidate_apply_reaches_isolated_acceptance` run failed
when an unbound receipt was accepted and passed after the guard changed.
The earlier debug executable first lacked its original dashboard assets.
After restoring the fixture assets, the CLI regression reproduced an unapplied
plan printed as a completed apply. The corrected stripped debug CLI had SHA-256
`0c4ddf646f57965467af318905bfeffe390afa486459d11d3e579498e3558b36`.
With that binary selected by `AGENT_BROWSER_FIXTURE_BIN`,
`pnpm test:workstation-install-fixture` passed the plan, accepted receipt and
actual apply cases. Both fixture hosts were retired with zero residue.
The only source edit after the build wrapped a test expression for Rustfmt.
Formatting and strict workspace Clippy passed.

The changes affect receipt admission and text reporting. The previous
process-continuity proof covers the unchanged execution path. The 215-test
result belongs to the earlier integration. No shared runtime was updated.
