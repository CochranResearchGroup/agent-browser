---
name: agent-browser
description: Browser task workflows through Agent Browser MCP, with CLI fallback. Use for website navigation, forms, login, extraction, screenshots, testing and browser automation.
allowed-tools: Bash(agent-browser:*)
---

# Agent Browser

- For shared profiles, retention and native Remote View, read [Service troubleshooting](references/service-troubleshooting.md).
- To develop or repair a SiteGuide, explore an app or report a defect, read [SiteGuide testing](references/siteguide-testing.md).
- To inspect an authorized Electron app, read [Electron](references/electron.md).

Warn about possible duplicate downloads and help locate the first copy in browser Downloads or at the destination. Honor retries immediately even if completion remains uncertain. Omit `requestId` or use a fresh one. Retry only the download.

For an uncertain browser action, inspect its original with `agent-browser --json mcp task-operation TASK REQUEST`. After background reconciliation checks the available evidence, **Outcome unknown** includes the action and its original time. Agent Browser stops checking that action and the browser remains usable. New owner evidence or an operator's `reconcile` request checks the original again. A new attempt requires a fresh instruction and a new request ID.

Change operation, artifact, reconnect and lane budgets live: [capacity guide](references/cli-and-service.md#task-operation-capacity).

Use `task_operation new_request_id` before a retriable dispatch, then reuse its ID. Settled originals have a seven-day default retry window. An expired ID sends no input. Only a fresh instruction warrants a fresh ID.

For recovery, capacity and owner continuation, see [continuation](references/cli-and-service.md#continue-after-a-refusal).

Open the existing profile normally. When there is no runtime owner and a local Chrome lock points to a missing process, Agent Browser clears the stale lock during authorized startup. Do not delete lock files or request repair for that finding alone.

Inspect an unfinished initial launch with `browser_command` using `action: "launch_status"` and `params.launchId` from the Open failure. This read works before a task exists. If Chrome occupies the profile, keep it open or close that exact window. Launch status reports the original worker boot evidence. A distinct Open can settle a legacy claim with no worker record once it verifies that the exact profile is vacant. A verified owner-host reboot clears prior-boot workers. Recovery checks current vacancy in both cases.

For MCP `browser_open`, supply an optional `requestId` when you need durable launch readback. Reuse the same arguments and request ID to check the original launch without dispatching another Open. Use a fresh request ID for a distinct Open.

For Native application-pool `remote_view_open`, use the top-level `openRequestId` for an initial Open. An identical retry returns launch readback. Existing-target selection uses its existing continuation.

On a Service State save error, preserve the original request ID. The state
transaction may have rolled back (`outcome=aborted`), may still replay
(`outcome=uncertain`), or may have published before journal cleanup failed
(`outcome=committed`). If recovery prevented a new save from starting,
the outcome belongs to the prior transaction. Preserve the journal. Run
the supplied `agent-browser service state validate --path <absolute-path> --json`
command to inspect the primary file without replay. Resolve the storage error
and verify the original request. Validation cannot establish whether a
browser action ran.

For `service_state_maintenance`, check `agent-browser service status` and wait
for cutover to finish. Retry only the request marked `no_effect` and
`retry_same_request`. Reconcile uncertain earlier work before continuing.
For `mcp read` storage failures, inspect `recovery.obstacle` and follow
`recovery.nextAction` without replaying earlier work.

For public refusal occurrence IDs and no-launch task error-log readback, see [the CLI and service reference](references/cli-and-service.md#recover-a-public-refusal).

Authelia supplies access; dashboard login, enrollment and roles are disabled.
If a dashboard startup script fails to load during an upgrade, the page reloads once.
If it still fails, use Reload dashboard to retry.

The dashboard rail header offers Open browser, SiteGuides and health. The selected session has Teach and CDP controls. The X beside a session name closes that session and its tabs while preserving siblings.

In the workspace Open browser dialog, select the desired profile and CDP mode, then click the installed browser to launch. Known builds are selectable while saved profiles load. Installed Brave and alternate builds are grouped by browser.

For enrolled Im Receipts profiles, use Open browser for viewing. Take control is available in the Browsers profile details and when you choose an existing profile in the Open browser dialog.

[Control and credentials](references/cli-and-service.md).

Treat build task counts as retained records. Linux startup preserves uncertain tasks and handoffs. For `profile_duplicate_build_unavailable`, check `failure.buildCheck` and inspect the original operation ID before retrying.

Builds: [defaults/readiness](references/cli-and-service.md#build-readiness).

`candidate status` exposes `coordinationLedger`; `candidate inspect` uses `--input-closure`; `candidate install` needs `--sealed-artifact`. [Guide](references/cli-and-service.md#sealed-candidate-maintenance).

Use `chromiumQ` when an explicit browser-build selection is needed. A missing
profile pin returns `browser_build_unavailable` before a new launch claim.
Inspect `browser_build` for the exact profile and review its `recovery.options`.
Use the chosen structured `cli` executable/arguments through the existing
explicit Remote View open path; current ChromiumQ comes from its ready manifest.
Preserve original tasks and inspect uncertain launch outcomes before selection.
Do not reset the profile or silently substitute another browser.
The legacy `stealthcdp_chromium` input continues to select the same browser
during migration. New service output uses `chromiumQ`.

When existing assignments have no observable viewing target, a fresh browser open requests another desktop until it finds a usable one or reaches the pool limit, provided the previous acquisition is confirmed. A confirmed replacement remains eligible if another desktop leaves the pool. Before reporting that no target is usable, a fresh open rechecks transient observation failures once. At the limit, restore a viewing target or make capacity available before opening again.

For `remote_view_pool_provisioning_failed`, Remote View exhausted both desktop reservations. Submit a fresh open for the same task once provisioning is available. If supplying a request ID, use a new one. An ambiguous acquisition keeps its original request for reconciliation.

If the open fails before creating a task, call `browser_command` with action `failure_log` and the returned `failure.occurrenceId` in `params.occurrenceId`. The matching record contains `details.providerCause` and `details.executableNextAction`.

New disposable-profile handoffs expire after seven days by default. Include the returned
handoff expiry when sharing the link. Durable-profile links default to perpetual validity.
The Handoffs drawer lets the operator extend a link or keep it indefinitely.

In **Open browser**, expand **Custom browser** to browse folders on the browser host or paste an absolute executable path. Inspect the browser and version, then open it. A fresh disposable launch skips migration review. In **Choose browser build**, compare the current configuration and selected build, check the affected tabs, and choose **Test with a copy** or **Use original profile**.

## Handoff creator context

A compatible Remote View gateway can open an administrator handoff directly on its verified desktop generation. Browser focus and usage registration are unnecessary for this redirect. Opening the desktop alone does not record first human use.


Immutable `serviceName`, `agentName` and concrete `taskName` attribute creation; they are not authenticated identity. [Creator context](references/cli-and-service.md#handoff-creator-context).

Open workspace health for ready and intentionally stopped desktop counts, a failed operation and its recovery action, or the selected viewer’s connection status.

The dashboard rail lists browser windows and tabs while session labels load. Select a tab to connect its known native desktop immediately. Focus and background inventory updates preserve the open viewer. The dashboard renews an expired signed focus request once while the same tab is selected. The daemon owns session attachment and tab expiry. Use Reconnect to desktop on a failed tile and the toolbar refresh for inventory.

The dashboard shows the opening browser in the rail. Retry checks the original launch after a lost response.

## MCP task workflow

New Chromium launches retain normal popup blocking. Trigger expected popup
workflows through an ordinary user-activation click. A workflow that explicitly
needs unsolicited popups may opt out with the existing browser launch args;
changing launch args does not reconfigure a retained browser.

Unrelated session metadata updates do not block ordinary activity on an unchanged browser; admission checks the current browser identity and conflicting close operations atomically.

Writer custody survives executable unlink.

For a named account and service, resolve the profile in the registry before opening a task. Use `agent-browser service profiles lookup --account-id '<account>' --target-service-id '<service-id>' --json`. Confirm the selected record contains both the requested account and service, then pass its registry ID to `browser_open` with `profileMode: "existing"`. Use `--search` for free-text hints. If a display-label search misses, retry with the structured fields before reporting the profile missing.

Use `browser_open` with `{"serviceName":"my-app","agentName":"editor","taskName":"Edit draft","profile":"editorial","profileMode":"persistent","taskKey":"editing","url":"https://example.com"}`. Read `data.taskId`, `profileId`, `browserId`, `tabId`, `url`. Address actions with `taskId`. Reuse `taskKey` to preserve the page/edits without navigation; distinct keys separate tasks. `browser_close` ends only the addressed task. After a reattached browser closes, the service retries exit observations for up to five seconds. If the result is uncertain, use the recovery action returned with the error.

Use `task_briefing` to read the addressed tab's inactivity policy, deadline and current holds. Unattended Contacts Receipts tasks get the service idle window by default. An upload or unsaved work may need a longer finite window. Use the [tab lifetime control](references/cli-and-service.md#retained-handoff-recovery) and keep the original handoff link for resumption.

Clicks deliver pointer input; verify page state. [Profile rules](references/cli-and-service.md#task-clicks-and-profiles).

Installed viewers: [qualification](references/cli-and-service.md#native-journey-qualification).

Use `browser_handoff({ "taskId": "<task-id>" })` for human assistance. The eye controls human input independently of agent input. Require `operatorVisible.state=ready`, return complete `data.handoffUrl`, retain the task ID and never assemble provider URLs. For `remote_view_public_origin_missing`, review `AGENT_BROWSER_PUBLIC_ORIGIN`; reconnect MCP after configuration changes. See [handoff recovery and configuration](references/cli-and-service.md#retained-handoff-recovery).

Reuse the same handoff after a CDP-free exit; reconcile interrupted conversions explicitly.
A confirmed mode change restarts the same profile, retains its tabs and session names, and updates every attached task to the replacement process. After exit, the old PID and desktop assignment are historical records, not reasons to refuse the replacement. Use Stock Google Chrome or configured Chromium StealthCDP. If a retained executable points to Chrome for Testing, select an approved build before relaunch and check profile compatibility.

The same durable handoff also survives several completed mode changes without being reopened between them. Rejoining requires a continuous recorded replacement chain and the exact current published process; missing or ambiguous history remains refused. An existing invitation keeps its control epoch and does not acquire human control merely by reconnecting.
Retained handoff recovery: [guide](references/cli-and-service.md#retained-handoff-recovery).

The green arrow controls fresh agent input. Read it with `browser_control` operation `automation_status`. Change it using `enable_automation` or `block_automation` only on human instruction. A request to click while blocked does not authorize enabling input. Use `browser_continue` for fresh observation with the same `taskId`. Preserve edits and the [pending-mode boundary](references/cli-and-service.md#retained-handoff-recovery). With automation blocked, use a structured selector, text, URL or load-state wait to observe progress. JavaScript wait predicates can change the page and require enabled automation.

Nested login outlines require same-frame boundary or bounded connected-field proof; conflicting mask/value evidence stays unverified. Distinct controls retain ambiguity.

Saved login: use [native login controls](references/cli-and-service.md#native-login-controls) with the retained episode; no password export or input replay.

For an operator-requested stuck-browser restart, inspect `mode`, then use `mode_convert` with that same mode and one stable `operationId`: `prepare`, then `relaunch` with `ownerConfirmed: true`. Keep the profile and logical tasks; reconcile lost replies on that operation and verify the retained page with `browser_continue`. Browser-scope `browser_close` is not the shared-browser restart path.

A mode change keeps the desktop and generation of an existing Native handoff. If that desktop is unavailable, inspect the original mode operation. Once the same assignment is available and the operation reports `launch_absent`, confirm `relaunch` on that operation.

## Standalone authentication

For same-tab Google or Microsoft sign-in, a client host can pass
`createProviderAccessReader` from `@agent-browser/client/provider-access`
as the `verifyAccess` callback to `verifyLoginAccess`. Configure the provider
(`google` or `microsoft`), application origin, pinned SiteGuide ID and digest,
MCP transport (`callTool`), independent current target reader (`readTarget`)
and private evidence recorder (`recordEvidence`). The recorder must return
the same evidence reference used for owner completion. Supply both account
and organization in the verification request. This read-only check requires
the original target to return to the application. Separate popup targets
and federated issuer origins need their own verifier.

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

Linux upgrades Service State automatically. Keep the selected `state.json` directory, retained source and journal together. Never restore JSON over SQLite. Resume an interrupted upgrade with a compatible binary after fixing storage.

For `service_state_unavailable`, run `agent-browser service recover --json` locally as the Service owner. Use `--restore` only when advised to stage a separate candidate. Historical profiles cannot establish authorization or earlier outcomes. Check `configurationContinuation`, `restoreBlocked` and `nextAction`. Exact reconstruction still requires current access and occupancy checks.

After a reboot, let Service verify host and occupancy before reacquiring a profile. For `service_job_lookup_interrupted`, repeat only the authorized profile query. For `service_job_outcome_unknown`, verify the original job and request IDs with the effect owner before any retry.

## Operator workspace

Read [Workspace](references/cli-and-service.md#operator-workspace) for tabs, sharing and handoffs. Focus needs an owned tab; reviews are opt-in. Rail catches up once. Remote View owns view/auth. Terminal pool replay retains history. Inspect diagnostic age, byte budgets and background reclamation with `agent-browser runtime history retention --json`.

Use **Use normal expiry** in the dashboard rail to preview and restore selected held tabs. Refresh an incomplete preview before applying. A green line shows the remaining lifetime of each timed tab. Hover or focus the row for its expiry or hold reason.

Use the code-brackets control on a selected browser to inspect the observed CDP setting or request a relaunch. Review affected tabs and unsaved changes first. Remote View keeps the operator’s automation-input setting for that desktop.

Manual workspace tabs use normal inactivity expiry unless the operator selects **Keep open after inactivity**.

[Manual login](references/cli-and-service.md#manual-login) is CDP-free. For CDP, end the process with browser scope and actor/reason, then reopen that profile.

## Capture browser lessons

After a semantic browser task reveals a reusable success or failure, use
`writing-for-agents` and follow [Capture and consolidate browser lessons](references/playbooks.md#capture-and-consolidate-browser-lessons) before closeout.

## Sharing a profile between tasks

Use a separate task/session and tab per workflow. Shared profiles share login and
persistent site state. Successful activity refreshes the addressed task and tab.
The owner tracks inactivity across restarts and automatically reclaims eligible
idle browsers and unreferenced disposable profiles. Read [sharing and continuity](references/cli-and-service.md#shared-profile-workflow-continuity)
before coordinating peers, foreground input or lifecycle effects.

## CLI fallback

If browser_open is absent, report missing MCP integration and use installed CLI help while configuring the client. Preserve task IDs, profiles, peers and uncertain originals. Read [CLI fallback](references/cli-and-service.md#cli-fallback) before maintenance, closed-task recovery or fallback commands.

## Application capability discovery

For a requested application and outcome, use the local catalog through
[family discovery](references/family-discovery.md). Resolve identity ambiguity
with [identity routing](references/family-identity.md), then follow
[method selection](references/family-method.md). Confirm the actual account
and workspace before acting. If coverage is missing, use the
[family development workflow](references/developing-automation-families.md)
and [inventory](references/family-inventory.md) to propose a candidate.
For grouped failures or schedule changes, follow [family maintenance](references/family-maintenance.md).

## ChatGPT

Use the operator's designated catalog and preferences. In a single-user setup,
check `$HOME/.local/state/agent-browser/automation-families/chatgpt/` for
`catalog.json` and `preferences.json` as described in [family discovery](references/family-discovery.md).
Verify the active account and workspace. A profile alias may name an account
whose workspace is Personal. A Project title alone cannot identify either.


For a new conversation, read the [ChatGPT SiteGuide](references/chatgpt.md).
For an existing turn or report, [resume the original conversation](references/chatgpt-recovery.md).
For a document critique, follow [attachment and artifact checks](references/chatgpt-artifacts.md).
For a named GPT or Project, [resolve the workspace resource](references/chatgpt-resources.md)
before opening it. Listing resources does not authorize a prompt.
Use [advanced ChatGPT coverage](references/chatgpt-advanced.md) for settings,
Sites, Dot, images, research and connectors. Resolve the requested workspace
before acting. A shared email can belong to multiple workspaces. Use a separate
task and tab for each conversation. Confirm the original turn before recovery.

## SiteGuide routines

Given a site and task, first call `browser_discover` with `category:"playbooks"`, the site URL in `site`, and the requested work in `task`. Compare the returned goals, then follow the matching working revision’s steps and check its expected results against the browser. Discovery works before opening a browser and needs no guide ID. A human can correct or reteach the procedure in SiteGuides while the current revision remains available.


For Outlook Online mail search or composition, calendar and Teams meetings,
Groups and membership, or contact lists, read the
[Outlook Online SiteGuide](references/outlook-online.md).

Discover `category:"playbooks"` and use `browser_command` in the existing task. Before login, hosted-helper use, guide development or bounded collection, read [SiteGuide routines](references/cli-and-service.md#siteguide-routines) and [the routine guide](references/playbooks.md). Verify the intended account/company; browser login and OAuth/API readiness are separate.

## References

Preserve peers and original task IDs during recovery. Discover advanced
operations with `browser_discover`. Read [commands](references/commands.md),
[auth and delivery recourse](references/authentication.md), [sessions](references/session-management.md)
and [diagnostics](references/cli-and-service.md#dashboard-summary-diagnostics).

## Additional operations

For an operator-requested fresh start, [runtime reset](references/cli-and-service.md#explicit-runtime-reset)
ends production tasks and unsaved pages. Read its preview and recovery procedure before applying it.
SiteGuides shows the newest 50 teaching jobs. Choose **Older teaching jobs** to browse earlier demonstrations. While the library is open, only visible jobs still processing refresh automatically. Interpretation runs one job at a time per teaching store and resumes queued jobs after a restart. When a reteaching question identifies a disputed step, your answer applies to that part of the procedure. The other improvements are retained.

For a human demonstration, select the live desktop and choose **Teach this site** in the rail. Remote View captures optional narration and attaches the recording when the operator stops.

Stopping a dashboard teaching recording automatically queues a background job.
You can leave the dashboard. SiteGuides shows **Processing**, **Needs your
answer**, **Ready for agents**, or **Failed** with **Retry**. If the agent
asks which procedure to follow, answer the question in SiteGuides. Retry uses
the same saved media. A completed guide becomes available to agents immediately.

Read [builds, modes, teaching and owner waits](references/cli-and-service.md#browser-mode-and-builds)
before those operations. Copies do not prove login; never replay pending or uncertain input.

Public task tools: `browser_snapshot`, `browser_screenshot`, `browser_click`,
`browser_fill`, `browser_navigate`, `browser_tab`, `browser_retention`,
`browser_reconnect`, `browser_policy`, `browser_artifact`.

Native saved entry/submit keeps exact-account, mask and ambiguity checks. `ownerTimeoutMs` (100..300000) and optional `ownerDeadlineAtMs` bound one invocation without renewing freshness or replaying input; see the Native workflow reference.

SDK:300s default. ACK-prefix resume keeps original clocks; never replay unknown input.

### Exact lost-task retirement

Read [exact retirement](references/cli-and-service.md#exact-lost-task-retirement) before browser `task_retirement`. Preserve task/operation IDs; never replay unknown input. Identity inspection accepts reconciled history; retirement remains strict.

[Window recovery](references/cli-and-service.md#replacement-placement).

Completed ordinary click/evaluate failures support original-request reconciliation
while the shared dispatcher supervisor remains alive. Exact producer completion,
current task/process/epoch and fresh target observation are required. Unknown
outcomes remain retained; this never permits replay or private/native input.


If the task has no tab (`mode_operation_tab_missing`), create one through `browser_tab` with `operation: "new"` and a stable `tabKey`, using `about:blank` or an explicitly requested read-only URL. This rejoins the verified browser without removing profile data. Then prepare the restart with the same operation ID. A recovery tab is a new action; it does not resolve or replay the original uncertain action.


## Evidence-backed login progress

Resume the original episode after a delayed return. Recheck the task if its
opener closed. A changed verification component or code warrants diagnosis.
Keep repeated observations quiet and never replay an uncertain submission.

Read [evidence-backed login progress](references/cli-and-service.md#evidence-backed-login-progress) for Auth progress, recovery, independent verification and continuation. Native ownership metadata never proves human activity.

Latency: [phases](references/cli-and-service.md#optional-command-latency-diagnostics).

[Login and grant continuation](references/cli-and-service.md#continued-login-and-scoped-override-capacity).

Time: [freshness and deadlines](references/cli-and-service.md#native-freshness-time).


For a configured CDP-free Auth Receipts route, `browser_command` with
`action: "native_paste_target"` returns the current native window binding to
the Auth owner. This is a read-only metadata action. Auth and Remote View
deliver the approved password privately. Use native input for focus and
submit only after acknowledged paste delivery.
