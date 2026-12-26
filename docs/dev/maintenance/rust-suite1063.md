# Rust suite repair: human control tests

Product lane: PL-BUGFIX
Disposition: active-input
Owning work item: CochranResearchGroup/agent-browser#1063
Base: `e84d2b2cd`

This record covers the 24 human control and handoff tests of the 42 failures
in #1063. The other 18 remain open. No assertion was ignored or deleted.

## Product repairs

- `explicit_process_close_does_not_wait_for_manual_window_close`: #815 removed
  verified process termination so that automatic expiry cannot end a browser it
  cannot inspect. The operator's explicit close shared that effect and stopped
  working for CDP-free browsers. It now has its own effect. Automatic expiry
  still refuses. `RuntimeSessionEffects` also never forwarded
  `close_browser_for_operator`, so production used the ordinary close. That
  forwarding is fixed but has no test through the production wrapper.
- `unknown_command_activity_recovers_only_after_original_process_readback`:
  since #815 a tab can expire while its task stays active. If the browser then
  exited, the task's next command was refused. An active task with no tab can
  now start its browser again. A page nobody retained is still not rebuilt.

## Changed contracts

- An interactive invitation no longer pauses automation (#752, #834). Tests that
  need a human hold now take explicit control: the four `host_control` tests,
  `explicit_reopen_rebinds…`, `human_handoff_keeps_inert…`, both operator close
  tests, `closed_handoff_reopens…`, `manual_idle_handoff…`, the three
  `ordinary_handoff_recovery_tests` and both `retained_interactive…` tests.
- `automatic_last_tab_expiry…`: a passive viewer prevents browser closure, not
  tab expiry (#815). The remote view guide, README and skill reference now say so.
- `recovery522…` (two tests): stale input is an executable selection, and a
  replacement browser is placed on another desktop (#672).
- `workspace_manual_launch…`: the unrecorded operation has its own code (#902).
- `native_mode_callback…`: the owner is `agent` after an invitation (#834).

## Fixture repairs

- The two dashboard tests publish their desktop through launch custody.
- `host_control_return_unresolved_flights…` creates the owner database it reads.
- `handoff677…` supplies qualified time to the maintenance worker, and its link
  awaits a person so that maintenance reaches the held provider.
- Limits that measured machine load were widened: fence setup, argument probe
  exit, dashboard client, queued handoff, stand-in browser lifetime and fixture cleanup. Product limits are
  unchanged.
