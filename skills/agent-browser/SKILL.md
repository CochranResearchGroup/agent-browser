---
name: agent-browser
description: Browser task workflows through Agent Browser MCP, with CLI fallback. Use for website navigation, forms, login, extraction, screenshots, testing and browser automation.
allowed-tools: Bash(agent-browser:*)
---

# Agent Browser

## Supervised Sanitizer sessions

Use `snapshot` to get protected accessibility rows and fresh element references.
Use `get text @e1`, `get value @e1`, `get attr @e1 title`, `get html @e1`,
`is visible @e1`, `fill @e1 hello`, `type @e1 world` or `click @e1` with an
actual returned reference. Click consumes its reference. Use `get title`,
`get url` or `screenshot` for protected page information. Results are JSON.
Screenshots contain an inline JPEG and metadata. File output, arbitrary
evaluation and unsupported reads are withheld. Never repeat an uncertain action.

The dashboard server can receive a separate private status endpoint through
`AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET`. Only a bound human superuser
can inspect the selected tab and open the shared editor.

A trusted supervisor can bind a Unix agent process to a private command
socket with `AGENT_BROWSER_SANITIZER_SOCKET`. Run `agent-browser sanitizer status`
to check integration, profile inheritance and connection status. The supervisor
sets the global default and profile overrides. An unset socket preserves ordinary
native startup. An unreachable configured socket refuses commands.

In a protected session only qualified commands are available. Never bypass a
refusal through another CLI, debugger, profile, viewer or file. Ask the operator
to check the integration. Only the operator can disable it. Changing optional
Sanitizer edits leaves mandatory protection in force.

## Working with browsers

- For shared profiles, retention and native Remote View, read [Service troubleshooting](references/service-troubleshooting.md).
- To develop or repair a SiteGuide, explore an app or report a defect, read [SiteGuide testing](references/siteguide-testing.md).
- To inspect an authorized Electron app, read [Electron](references/electron.md).

Warn about possible duplicate downloads and help locate the first copy in browser Downloads or at the destination. Honor retries immediately even if completion remains uncertain. Omit `requestId` or use a fresh one. Retry only the download.

For **Outcome unknown**, inspect the original with `agent-browser --json mcp task-operation TASK REQUEST`. Never repeat without fresh instructions and a new request ID.

For `service_job_lookup_interrupted`, the service recorded a stopped read-only lookup without replay. Inspect the exact job with `agent-browser --json service jobs --id JOB`. Submit a new query only with current authorization.

Read [Profile startup, recovery and handoff context](references/cli-and-service.md#profile-startup-recovery-and-handoff-context).

## MCP task workflow

New Chromium launches retain normal popup blocking. Trigger expected popup
workflows through an ordinary user-activation click. A workflow that explicitly
needs unsolicited popups may opt out with the existing browser launch args;
changing launch args does not reconfigure a retained browser.

Writer custody survives executable unlink.

For a named account and service, resolve the profile in the registry before opening a task. Use `agent-browser service profiles lookup --account-id '<account>' --target-service-id '<service-id>' --json`. Confirm the selected record contains both the requested account and service, then pass its registry ID to `browser_open` with `profileMode: "existing"`. Use `--search` for free-text hints. If a display-label search misses, retry with the structured fields before reporting the profile missing.

Use `browser_open` with `{"serviceName":"my-app","agentName":"editor","taskName":"Edit draft","profile":"editorial","profileMode":"persistent","taskKey":"editing","url":"https://example.com"}`. Read `data.taskId`, `profileId`, `browserId`, `tabId`, `url`. Address actions with `taskId`. Reuse `taskKey` to preserve the page/edits without navigation; distinct keys separate tasks. `browser_close` ends only the addressed task. After a reattached browser closes, the service retries exit observations for up to five seconds. If the result is uncertain, use the recovery action returned with the error.

Check idle deadlines and holds with `task_briefing`. See [activity and recovery](references/cli-and-service.md#activity-and-recovery-details).

Clicks deliver pointer input; verify page state. [Profile rules](references/cli-and-service.md#task-clicks-and-profiles).

Installed viewers: [qualification](references/cli-and-service.md#native-journey-qualification).

Use `browser_handoff({ "taskId": "<task-id>" })` for human assistance. The eye controls human input independently of agent input. Require `operatorVisible.state=ready`, return complete `data.handoffUrl`, retain the task ID and never assemble provider URLs. For `remote_view_public_origin_missing`, review `AGENT_BROWSER_PUBLIC_ORIGIN`; reconnect MCP after configuration changes. See [handoff recovery and configuration](references/cli-and-service.md#retained-handoff-recovery).

Read [Rejoining a converted desktop](references/cli-and-service.md#rejoining-a-converted-desktop).

Check `browser_control` with `automation_status`. Change automation only on explicit human instruction. While blocked, observe via `browser_continue` or structured waits. Never use JavaScript waits while blocked.

Nested login outlines require same-frame boundary or bounded connected-field proof; conflicting mask/value evidence stays unverified. Distinct controls retain ambiguity.

Saved login: use [native login controls](references/cli-and-service.md#native-login-controls) with the retained episode; no password export or input replay.

Read [Requested browser restart](references/cli-and-service.md#requested-browser-restart).

## Standalone authentication

Read [Same-tab identity verification](references/cli-and-service.md#same-tab-identity-verification).

For sign-in, SSO, a password chooser, passkeys or MFA, start with
`~/.local/share/agent-skills/store/agent-browser-auth/current/SKILL.md`.
In a source checkout use `skills/agent-browser-auth/SKILL.md`. If the family
is absent, use [the bundled login guide](references/authentication.md)
and report the installation gap.

On `auth_unavailable`, an empty exact-host search or a different saved login
host, [recover the login](references/authentication.md#recover-a-login) before
requesting human input. Search by service and intended account. Keep the
actual receiving origin and the original browser task.

For Iowa State Outlook, follow the [Iowa State sign-in steps](references/authentication.md#iowa-state-outlook-sign-in)
through native security-key dismissal, password entry and the SMS option under additional verification methods.

Follow explicit service authentication instructions and authorized credential paths. Keep credential pairs together and secrets inside private input channels. Read [standalone authentication](references/cli-and-service.md#standalone-authentication) before Auth discovery or saved-password use.

## Hosted workflow guidance v1

Read [host integration](references/host-integration.md) before placement,
attachment, sharing or takeover. Preserve existing task ownership. Discover
runtime schemas; visible pixels do not prove account or input ownership.
For advanced operations and recovery, read [workflow transport](references/cli-and-service.md#retained-workflow-transport).
Return, store, and reopen only `handoffUrl`, the opaque `/remote-view/<handoff-id>` URL.
For route-bound reconnect, require fresh `operatorVisible.state=ready` for the original target. A retained receipt or matching URL alone cannot prove visibility.
Never send providerExternalUrl or raw Guacamole URLs.
Page actions require `taskId`; retries keep the same task and request identity.

Read [Service recovery and shared workspaces](references/cli-and-service.md#service-recovery-and-shared-workspaces).

## CLI fallback

If browser_open is absent, report missing MCP integration and read [CLI fallback](references/cli-and-service.md#cli-fallback).

On a preserving workstation reapply, `already_selected` refers to the original
accepted transaction. Use `agent-browser install doctor` for current health.
A `same-binary-configuration-plan` leaves the requested changes unapplied.
For a reviewed candidate, the accepted receipt must also match the candidate
ID and artifact seal. If either is missing or differs, inspect the original
transaction before continuing.

## Application capability discovery

For a requested application and outcome, use the local catalog through
[family discovery](references/family-discovery.md). Resolve identity ambiguity
with [identity routing](references/family-identity.md), then follow
[method selection](references/family-method.md). Confirm the actual account
and workspace before acting. If coverage is missing, use the
[family development workflow](references/developing-automation-families.md)
and [inventory](references/family-inventory.md) to propose a candidate.
For grouped failures or schedule changes, follow [family maintenance](references/family-maintenance.md).

For Claude web connector inventory, OAuth setup or a hosted read, use
[Claude connectors](references/claude-connectors.md).
For ChatGPT plugin installation, OAuth recovery or a hosted test, read
[ChatGPT plugins](references/chatgpt-plugins.md).
Read [ChatGPT and SiteGuide workflows](references/cli-and-service.md#chatgpt-and-siteguide-workflows).

Remote View inventory 401 asks for Remote View sign-in. For 403, check account access. Refresh after signing in.

## References

Preserve peers and original task IDs during recovery. Discover advanced
operations with `browser_discover`. Read [commands](references/commands.md),
[auth and delivery recourse](references/authentication.md), [sessions](references/session-management.md)
and [diagnostics](references/cli-and-service.md#dashboard-summary-diagnostics).

Read [Additional operations and teaching](references/cli-and-service.md#additional-operations-and-teaching).

Read [builds, modes, teaching and owner waits](references/cli-and-service.md#browser-mode-and-builds)
before those operations. Copies do not prove login; never replay pending or uncertain input.

Public task tools: `browser_snapshot`, `browser_screenshot`, `browser_click`,
`browser_fill`, `browser_navigate`, `browser_tab`, `browser_retention`,
`browser_reconnect`, `browser_policy`, `browser_artifact`.

Read [Saved entry and lost task recovery](references/cli-and-service.md#saved-entry-and-lost-task-recovery).

## Evidence-backed login progress

Resume the original episode after a delayed return. Recheck the task if its
opener closed. A changed verification component or code warrants diagnosis.
Keep repeated observations quiet and never replay an uncertain submission.

For service authentication runs, check `journeyRole` on the original run’s
status. Wait while a peer owns input. A waiting run can resume after qualified
expiry of an earlier run whose browser work never started. On `verify`, check
your own tab without raising it. On `reconcile`, inspect the original effect.
Never use a peer’s run ID or
change the shared workspace to resolve a conflict.

Read [evidence-backed login progress](references/cli-and-service.md#evidence-backed-login-progress) for Auth progress, recovery, independent verification and continuation. Native ownership metadata never proves human activity.

Latency: [phases](references/cli-and-service.md#optional-command-latency-diagnostics).

[Login and grant continuation](references/cli-and-service.md#continued-login-and-scoped-override-capacity).

Time: [freshness and deadlines](references/cli-and-service.md#native-freshness-time).


For a configured CDP-free Auth Receipts route, `browser_command` with
`action: "native_paste_target"` returns the current native window binding to
the Auth owner. This is a read-only metadata action. Auth and Remote View
deliver the approved password privately. Use native input for focus and
submit only after acknowledged paste delivery.
