# Renew a tab's inactivity timer when a person works in it

Product lane: PL-BUGFIX
Work item: CochranResearchGroup/agent-browser#1065

## Problem

Work in a tab by a person or an agent is tab activity (`CONTEXT.md`). Agent
actions renewed the tab's inactivity window. A person's input did so only at
first confirmed use of the handoff link, so a tab could expire while a person
was typing in it.

## Change

Remote View already reports human input through the authenticated
`activity_handoff` callback. Agent Browser validated it and recorded nothing.
Now, after the callback confirms the exact handoff, target and viewing
generation, it sends the owner operation `record_human_activity`.

- The owner rechecks the target digest, then advances the existing activity
  time of that tab and its task. StableTime expiry observation is unchanged.
- Activity time never moves backwards. If the wall clock steps back, it still
  advances by one millisecond, because expiry restarts on a new value.
- Input does not wait for the owner. One reporter per target writes at the
  start of work, at most once per interval, and once after the last input. The
  interval is a quarter of the shortest applicable window, from 1 to 30 seconds.
- Viewing, reconnecting, `inspect`, taking control and rejected callbacks
  record nothing. Public service requests cannot use the operation.

## Limitation

Remote View does not send the callback during an explicit takeover, so that
input is not yet reported. CochranResearchGroup/remote-view#1149 tracks it.

## Tests

- `human_input_renews_only_its_tab_until_a_full_quiet_window_passes`
- `native_mode_callback_relays_only_the_retained_task_and_never_acquires_another_owner`
- `public_service_request_cannot_drive_private_native_use_operations`
- `a_burst_of_work_reports_first_and_last_then_goes_quiet`

The first three failed before the change.
