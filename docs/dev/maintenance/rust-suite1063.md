# Rust suite repair for issue #1063

Product lane: PL-BUGFIX
Disposition: active-input
Owning work item: CochranResearchGroup/agent-browser#1063
Base: `e84d2b2cd`

PR #1076 addressed the first 24 human control and handoff failures.
The remaining 18 cases follow below. Full acceptance requires a passing
comprehensive run on main.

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

## Remaining 18 cases after PR #1076

The follow-up includes PR #1077 from main at `1b7e7b4ca`.

- Six missing clock fixtures affected the native owner allowance test, challenge
  task start, both native policy publication focus tests and both native owner
  policy tests. Captures need qualified time from the same test clock.
- The missing original capture test also needs a private fixture key for caller
  fingerprinting and a clock for admission before the original lookup. It still
  requires the specific missing observation error and zero transport effects.
- Desktop demand uses vacant desktops first and falls back to observed occupied
  desktops only at the growth limit (5fd702a02). Unobserved desktops stay out.
- Stale launch admission compares profile inputs (4533bc711). Advance the
  selected profile operation instead of an unrelated session counter.
- Exact tab expiry commits before browser maintenance (daa274729). A later
  failure preserves the sessions and tab history. Only the browser close
  belongs to the retirement journal. The host lost a borrowed tab hold between
  phases and dispatched an uncertain close twice. The host now carries the
  affected session forward. The regression test recorded two attempts before
  the fix and one afterward, with unrelated expiry still committed.
- Disabled native input now reports unavailable owner evidence. A private
  assignment read reports owner failure without ending a grant. Both tests
  check the precise current refusal.
- Two field ledger tests predated openRequestId. It counts toward the 103
  fields but applies only to a launching remote view request.
- HTTP and MCP log separate refusal occurrences. Validate distinct UUIDs and
  compare every other field exactly.
- The public tool catalog grew beyond 15,000 bytes. Omit redundant titles and
  shorten text while retaining the byte limit. Check the taskless launch and
  failure readback alternatives, including the occurrence requirement.
- The job timeout fixture allowed only 100 ms for follow-up work. Keep the
  10 ms timeout and require follow-up well before the simulated job ends.
- The workspace launcher HTTP test timed out twice and passed unchanged on
  retry. The combined run reproduced the timeout. On Linux the isolated
  HTTP child now inventories its own compiled Chromium fixture, verifies its
  build ID and retains the 60 second deadline. This separates the catalog
  assertions from the size and number of browsers installed on the host.

## Two additional failures during comprehensive validation

- A connection with no request bytes reproduced the owner callback test
  failure while a trace showed no proxy connection to fallback. The original
  connection remains unattributed. The tests now observe backend attempts
  within the proxy task. A safe GET must try both destinations in order.
  A mutation must try only the selected backend.
- The SQLite commit held the lock for 825 ms in the combined run. With a
  10,543,104-byte fixture, an isolated run measured 265 ms and another with
  test-profile SHA-256 optimization measured 55 ms. A traced run under load
  still measured 612 ms. Run both stores' timing checks serially after both
  lanes finish. Keep the 500 ms limit and the original fixture.
