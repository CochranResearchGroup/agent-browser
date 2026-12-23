# Shared browser troubleshooting

## Can the task use the right profile?

Use a disposable profile for isolated work. For an existing account, resolve
the account and service with `agent-browser service profiles lookup` before
opening a task. Verify the application account and organization on the page.
If the saved profile needs seeding, follow its readiness instructions. Keep
credentials inside the approved private channel.

Give each workflow a separate task and tab. Reuse a compatible retained
browser through the service. If another principal holds the lease, wait or
report the conflict. Never start a second process on that profile or take
over a peer tab. Continue an interrupted task by its existing ID. Close only
your task when finished. Leave retention and reclamation to the service.

## Can a person see the desktop?

When help is needed, call `browser_handoff` on that task. Share only the
returned opaque `handoffUrl` once `operatorVisible.state=ready`. Reconnect
through the same link. After the person returns control, use
`browser_continue` and verify the original tab, account and visible result
before acting. Preserve their edits.

If the viewer fails but the task is healthy, keep the task. Continue only
work that needs no human input. Check the specific handoff and native Remote
View readiness before considering a new route. Avoid provider URLs and
display overrides.

## Does a diagnostic affect this request?

Use `browser_discover` or installed CLI help for the scoped diagnostic.
A global doctor warning alone does not block an otherwise healthy task.
For capacity pressure, record the requested operation, affected profile or
task, observed blocker and safe next step. Keep identifiers in the private
work record. Leave peer sessions, profiles and processes intact. If a write
may have reached the site, reconcile its original receipt before retrying.
