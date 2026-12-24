# Shared browser troubleshooting

## Select an existing profile

Reuse an existing task by ID. For a new task with a named account, start here.

```sh
agent-browser service profiles lookup --account-id '<account>' --target-service-id '<service-id>' --json
```

Use `chatgpt` or `claude` for the respective service ID. Check each
`data.rankedProfiles[].profile` record for `accountIds`, `accountLabels`,
`targetServiceIds` and `authenticatedServiceIds`. A service-only search can
miss a session held in a shared sign-in profile. If necessary, repeat with
only the account ID. Use `--search` for labels.

- Prefer an exact account and service pair. A service match alone can belong
  to someone else.
- `selectedProfileMatch.reason` can be `account_match` even when the target
  service is absent. Treat a unique, authorized account match as a candidate
  for a read-only check. For example, a Google profile may already be signed
  into Claude. Check the profile access policy and readiness first.
- If multiple candidates remain, resolve the requested workspace or ask
  which profile to use. Never try a series of accounts.

Pass the registry ID to `browser_open` with `profileMode: "existing"` and a
fresh task key. Verify the email and active workspace in the site's account menu
before any changes. For Claude, open the sidebar account menu. For ChatGPT,
check Settings → Account and the workspace switcher. Stop on a mismatch.
If signed out, follow the profile's sign-in guidance. Keep credentials private.
Use disposable profiles for isolated work without an existing identity.

### Selector conflict

On `browser_session_profile_selector_conflict`, inspect the original outcome
and active sessions first. Never replay an uncertain action. Compare the
registry ID and directory with `agent-browser --json runtime list` and the
registered catalog entry. Compare paths with `realpath`. Stop for different
IDs, different directories, ambiguous ownership or a conflicting lease.

A configured symlink and its resolved path can select the same directory yet
fail a literal path comparison. If the original open had no effect, the
catalog ID is unique and no active owner holds the profile, select the ID
alone. When the default configuration injects the duplicate path, use a
private, invocation-only config that omits that path and preserves required
launch and policy settings. Leave the original config and catalog intact.

```sh
agent-browser --config "$CONFIG" --runtime-profile "$PROFILE_ID" --session "$SESSION" open "$URL"
agent-browser --config "$CONFIG" --runtime-profile "$PROFILE_ID" --session "$SESSION" snapshot -i
```

Use a unique session name. Verify the account again. Close only this session
with the same flags and `close`. Do not move, copy or reset the profile.

### Shared tasks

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
