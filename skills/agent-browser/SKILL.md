---
name: agent-browser
description: Browser automation via MCP or CLI for navigation, forms, login, extraction, screenshots and testing.
allowed-tools: Bash(agent-browser:*)
---

# Agent Browser

Check `agent-browser sanitizer status`. Follow [policy and upgrades](references/cli-and-service.md#supervised-sanitizer-sessions). Refresh refs on change. Honor refusals. MCP `browser_command` evaluate only when disabled. Scope grants and reads. Never replay uncertain jobs. Originals need private grants. Human previews only. Reopen Native shield on navigation.

For signed-in work, [select an existing profile](references/service-troubleshooting.md#select-an-existing-profile) by account ID or label and service. No account match means `not_found`. Service-only lookup can miss sessions. The guide covers native Remote View.

## Working with browsers

- For SiteGuides, exploration and defects, read [SiteGuide testing](references/siteguide-testing.md).
- For authorized Electron inspection, read [Electron](references/electron.md).

Warn about possible duplicate downloads and help locate the first copy in browser Downloads or at the destination. Honor retries immediately even if completion remains uncertain. Omit `requestId` or use a fresh one. Retry only the download.

For **Outcome unknown**, inspect the original with `agent-browser --json mcp task-operation TASK REQUEST`. Never repeat without fresh instructions and a new request ID.

For `service_job_lookup_interrupted`, inspect the exact job with `agent-browser --json service jobs --id JOB`. Query again only with current authorization.

Read [Profile startup, recovery and handoff context](references/cli-and-service.md#profile-startup-recovery-and-handoff-context).

## MCP task workflow

Only the runtime host upgrades an older Browser Runtime database to schema 10. It verifies a separate backup of the database and control files before converting records. If a client reports that migration is required, arrange an authorized host upgrade. Reconnect MCP with the current executable afterward. Preserve the upgraded store and its action receipts. Restoring an older backup could repeat a completed action.

Read [Chromium popup handling](references/cli-and-service.md#chromium-popup-handling).

Writer custody survives executable unlink.

Read [Account and service lookup](references/cli-and-service.md#account-and-service-lookup).

Use `browser_open` with `{"serviceName":"my-app","agentName":"editor","taskName":"Edit draft","profile":"editorial","profileMode":"persistent","taskKey":"editing","url":"https://example.com"}`. Read `data.taskId`, `profileId`, `browserId`, `tabId`, `url`. Address actions with `taskId`. Reuse `taskKey` to preserve the page/edits without navigation; distinct keys separate tasks. `browser_close` ends only the addressed task. If closure is uncertain, use the returned recovery action.

Check idle deadlines and holds with `task_briefing`. See [activity and recovery](references/cli-and-service.md#activity-and-recovery-details). The guide also explains pending `dispatchScope`.

Clicks deliver pointer input; verify page state. [Profile rules](references/cli-and-service.md#task-clicks-and-profiles).

Installed viewers: [qualification](references/cli-and-service.md#native-journey-qualification).

Use `browser_handoff({ "taskId": "<task-id>" })` for human assistance. The eye controls human input independently of agent input. Require `operatorVisible.state=ready`, return complete `data.handoffUrl`, retain the task ID and never assemble provider URLs. For `remote_view_public_origin_missing`, review `AGENT_BROWSER_PUBLIC_ORIGIN`; reconnect MCP after configuration changes. See [handoff recovery and configuration](references/cli-and-service.md#retained-handoff-recovery).

Read [Rejoining a converted desktop](references/cli-and-service.md#rejoining-a-converted-desktop).

Check `browser_control` with `automation_status`. Change automation only on explicit human instruction. While blocked, observe via `browser_continue` or structured waits. Never use JavaScript waits while blocked.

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

Check `candidate status` and `coordinationLedger`. Run `candidate inspect` before authorized `candidate install` with `--input-closure` and `--sealed-artifact`.
See [Preserving workstation reapply](references/cli-and-service.md#preserving-workstation-reapply).

## Application capability discovery

Use the local catalog via
[family discovery](references/family-discovery.md). Disambiguate via [identity routing](references/family-identity.md), then follow
[method selection](references/family-method.md). Confirm the actual account
and workspace before acting. For gaps use
[family development workflow](references/developing-automation-families.md)
and [inventory](references/family-inventory.md) to propose a candidate.
For grouped failures or schedule changes, follow [family maintenance](references/family-maintenance.md).

For Claude web connector inventory, OAuth setup or a hosted read, use
[Claude connectors](references/claude-connectors.md).
For ChatGPT plugin installation, OAuth recovery or a hosted test, read
[ChatGPT plugins](references/chatgpt-plugins.md).
Read [ChatGPT and SiteGuide workflows](references/cli-and-service.md#chatgpt-and-siteguide-workflows).

For Native target, focus or Remote View inventory failures, check `failure.providerCause` and the original desktop before retrying. Read [Native failure causes](references/cli-and-service.md#native-failure-causes).

For operator-directed retirement only, read [Terminal workstation shutdown](references/cli-and-service.md#terminal-workstation-shutdown) before planning or applying it.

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

Read [Shared authentication run roles](references/cli-and-service.md#shared-authentication-run-roles).

Read [evidence-backed login progress](references/cli-and-service.md#evidence-backed-login-progress) for Auth progress, recovery, independent verification and continuation. Native ownership metadata never proves human activity.

Latency: [phases](references/cli-and-service.md#optional-command-latency-diagnostics).

[Login and grant continuation](references/cli-and-service.md#continued-login-and-scoped-override-capacity).

Clock failures: check the generation's StableTime launcher before reporting an outage. [Freshness and deadlines](references/cli-and-service.md#native-freshness-time).

CDP-free Auth Receipts password delivery uses `browser_command`: [native paste target](references/cli-and-service.md#native-paste-target).

After upgrades, see `latestTransaction.mcpClientRecovery` for MCP status and reconnect guidance.
