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

The isolated final CLI returned the original receipt byte for byte. A changed
port produced a plan. Independent process checks verified the runtime host,
dashboard and Chrome identities across reapply and the original task continued.
The final source-free fixture exercised a distinct executable for upgrades and
rollback. Initial harness timeouts and a profile ownership assertion occurred
before final qualification. The fixture verified cleanup with no survivors.
Historical same-generation recovery also passed.
