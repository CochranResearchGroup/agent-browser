<p align="center">
  <img src="assets/branding/agent-browser-logo.png" alt="Agent Browser: teal rosette wearing a secret-agent hat and sunglasses" width="180" height="180" />
</p>

# agent-browser

Inspect an unfinished initial launch with `browser_command` using `action: "launch_status"` and `params.launchId` from the Open failure. This read works before a task exists. If Chrome occupies the profile, keep it open or close that exact window. Launch status reports the original worker boot evidence. A distinct Open can settle a legacy claim with no worker record once it verifies that the exact profile is vacant. A verified owner-host reboot clears prior-boot workers. Recovery checks current vacancy in both cases.

For MCP `browser_open`, supply an optional `requestId` when you need durable launch readback. Reuse the same arguments and request ID to check the original launch without dispatching another Open. Use a fresh request ID for a distinct Open.

For Native application-pool `remote_view_open`, use the top-level `openRequestId` for an initial Open. An identical retry returns launch readback. Existing-target selection uses its existing continuation.

#For an uncertain browser action, inspect its original with `agent-browser --json mcp task-operation TASK REQUEST`. After background reconciliation checks the available evidence, **Outcome unknown** includes the action and its original time. Agent Browser stops checking that action and the browser remains usable. New owner evidence or an operator's `reconcile` request checks the original again. A new attempt requires a fresh instruction and a new request ID.

## Task operation capacity

Inspect or update capacity through the existing task-operation interface:

```json
{"name":"browser_command","arguments":{"taskId":"session:report","action":"task_operation","params":{"operation":"capacity","scope":"task","policy":{"initialCapacity":256,"extensionIncrement":256,"maximumCapacity":4096}}}}
```

Omit `policy` to inspect usage and the effective policy. Use `scope:"defaults"`
for default policy and `scope:"task"` for a retained task override. Updates do not
restart or rename the task. The initial default is 256, the default increment
is 256 and the default maximum is 4,096 active records.

Admission archives acknowledged completed operations before extending active
capacity. Original operation lookup and duplicate detection include archived
records. Pending and uncertain operations remain active. Native episode and
attempt checks include archived history. Archival retains evidence; it does not
delete records or reset an attempt budget.

Completed operations have a seven-day retry window by default. Set the optional
positive `retryWindowMs` on the capacity policy to change the window for newly
settled operations. Automatic cleanup uses qualified time and preserves Native
attempt evidence while its task needs it. Within the window, retry the same
request ID to recover the original result. An expired retry sends no input.
Issue a fresh ID only for a new instruction.

Ordinary addressed commands obtain versioned request IDs automatically. For a
retry across a lost response, call `task_operation` with
`{"operation":"new_request_id"}` before dispatch and supply the returned
`requestId` on every attempt. Older client-supplied IDs keep compact duplicate
markers. After upgrading every client for a task, use `migrate_request_ids`
with that task's settled versioned `requestId` to retire its legacy namespace.
Keep legacy compatibility for tasks used by Native Saved Login or Native
challenge SDK helpers that require their caller's original ID format.
Future unknown legacy IDs on that task receive the expired response. Saving a
custom retry window or running the first background pass over a populated
receipt store migrates it to runtime schema 9. Earlier runtimes cannot open
the migrated store. Cleanup conservatively uses
the first qualified time bound after settlement. The retained result remains
available while that bound or the cleanup worker is delayed.

The browser owner records an operation's result before it replies. If the client
times out or exits, read the original operation later to see that result. If the
owner also stopped, the lookup reports `nextAction: "reconcile_original_outcome"`.
Then call `task_operation` with `{"operation":"reconcile","requestId":"ID"}` to
record the outcome as unknown. Neither step sends the action again.

If unsettled operations fill the configured maximum, inspect and reconcile the
originals or increase the appropriate configured capacity through this interface.
Changing a request ID does not make an uncertain effect safe to repeat.
The first archive promotes the runtime database to schema 6; older binaries
must not consume that database and silently forget archived duplicate protection.


Retention and popup admission use optional positive `maximumRetentionClaims`
(default 4096) and `maximumPopupAdmissions` (default 64) in the same live policy.
Retention admission counts all retained unreleased claims; released original
history remains inspectable and does not consume admission. Guest expiry never
releases a claim. Capacity status reports `retentionClaimActiveCount`,
`retentionClaimReleasedHistoryCount`, `retentionClaimCountScope`,
`retentionClaimLimit` and `popupAdmissionLimit` with the effective policy source.
Popup refresh admits a bounded batch and reports `deferredEligibleTargetCount`
instead of refusing the original task. Raise its live policy and refresh the same
task to admit remaining eligible targets; no input replay or permission change.

Reconnect receipts use optional positive `maximumReconnectRequests` (default 128).
Runtime lanes use `maximumRuntimeLanes` (default 64) from system defaults only;
task overrides do not change host-wide capacity. Update these fields through the
existing `task_operation` capacity interface. Readback reports
`reconnectRequestLimit`, `runtimeLaneLimit` and `runtimeLanePolicySource`.
Increasing a limit admits new work without removing original reconnect receipts
or existing lanes. Lowering a limit never evicts an existing lane. The runtime
manifest reports its startup snapshot, not current policy.

### Live teaching capacity

Existing client teaching review, submission and workspace owners expose
`capacity()` for effective policy and `capacity(partialPolicy)` for live updates.
Pass initial `teachingCapacity` in client options or trusted installed host JSON:
`{"maximumLineageRevisions":512,"maximumRetainedContexts":4096,"maximumCatalogEntries":4096}`.
Defaults are 256 lineage revisions and 4096 working contexts/catalog entries.
Values are positive safe integers. The host rereads private configuration each
run. Increasing a limit preserves append-only history, duplicate detection and
provenance. Lowering future admission does not truncate historical lookup or
change task permissions. No restart, deletion or new approval interface is needed.

### Deferred legacy expiry

Automatic task/tab expiry and disposable-profile deletion are deferred when their
starting timestamps have only guest-clock evidence. A clock jump cannot authorize
those destructive effects. `browser_session_reap` reports `maintenanceEvidence`
with `unqualified_legacy_start`; this does not claim qualified automatic cleanup.
Use retained task status/briefing for inspection and explicit scoped close under
existing authority when work is finished. Browser work and explicit close remain
independent of this maintenance timing qualification.

### Continue after a refusal

Use the existing `browser_command` action `failure_recovery` with
`params:{"operation":"inspect","occurrenceId":"RETURNED-UUID"}` and the original
`taskId` when available. `packet` returns sanitized escalation context; `history`
reads retained attempts. These reads do not dispatch browser input.

`run` accepts a stable UUID `attemptId` and optionally one declared `remedy`
containing `tool` and `arguments`. It performs registered inspection, one supported
remedy and verification. Supported remedies use existing task-bound observation,
reconnect, capacity or owner-proof reconciliation interfaces. Original input and
permission overrides are excluded. The same attempt and arguments return its
retained result; changed arguments conflict. After interruption, `reconcile`
verifies the retained attempt without repeating its remedy.

Configure budgets live with `params:{"operation":"configure","scope":"task",
"actor":"AGENT","reason":"REVIEWED REPAIR","policy":{"maxAttempts":5,
"maxNoProgress":3}}`. Use `scope:"defaults"` for defaults. Defaults are three
attempts and two consecutive checks without progress; zero `maxAttempts` disables
automatic recovery. Optional positive `maxDurationMs` checks supported StableTime
observation bounds before subsequent remedy and verification dispatch. It does not
promise delivery or completion by a deadline. Without it, ordinary recovery reads
add no timing gate. An unqualified client, service bound or elapsed interval pauses
only these budgeted steps; inspect, history and escalation remain available.
Inspection and history remain available after exhaustion.
Updates preserve prior attempts and require no restart or recompile. Configuration
and actor labels do not grant new permissions or authenticate the caller.

CLI clients use `agent-browser --json mcp failure-recovery '<JSON request containing
taskId and params>'`. `agent-browser --json mcp task-operation TASK REQUEST reconcile`
settles an original failure only from verified owner evidence of no dispatched
input. Its state is `owner_refused_no_effect`, never a successful acknowledgement.
A new input intent still needs fresh observation and existing authority. First
such settlement promotes runtime schema to 7; older readers must refuse it.

After ordinary work resumes, `record_resume` accepts the recovery `attemptId`,
original occurrence, acknowledged new `requestId` and `actor`. It verifies that
exact task operation's owner acknowledgement. The association is caller supplied;
it does not establish website success or task completion. Attempt and outcome
journal records link the original occurrence without copying private input.

Legacy helper callbacks without owner-qualified executable expiry now return
`helper_grant_time_unqualified` before new private input. Original request
inspection/reconciliation and independently verified prior completion remain
available. Continue through the existing authenticated owner SDK
(`createOwnerLoginPlaybook` / `connectHostedAuthHelper`) under its current grants;
caller timestamps or assertions cannot qualify a new credential use. Teaching
sources with finite, unqualified expiry similarly use current recording-owner
pin/qualified-read recourse; owner revocation and deletion still apply.

### Recover a public refusal

Workflow refusals preserve structured `failure` recourse alongside the original
message, request and operation evidence. `failure.occurrenceId` identifies a
private journal occurrence. `failure.logging.state=durable_pending` means the
record is in durable custody awaiting journal projection; `failed` reports a
logging failure separately from the original refusal. An uncertain effect is
never permission to repeat input.

Read recent task-scoped records without starting a browser:

```json
{"name":"browser_command","arguments":{"taskId":"session:report","action":"failure_log","params":{"occurrenceId":"RETURNED-OCCURRENCE-ID","limit":100}}}
```

A known `occurrenceId` can be looked up without `taskId`, including admission
failures before task creation. HTTP clients can use
`GET /api/service/failures?occurrenceId=RETURNED-OCCURRENCE-ID`.

Omit `occurrenceId` for recent task records. Filtering occurs before the result limit, so unrelated polling failures do not
hide the selected occurrence. At most `limit` matching records are returned. The authenticated
`GET /api/service/failures` and private journal remain available for diagnostics.
Use the returned `executableNextAction` for supported inspection. Inspection
itself does not resolve an uncertain operation or establish that replay is safe.

Make real browser work easier to complete, hand to a person, and continue afterward.

Agent Browser provides reusable browser operation, task-appropriate disposable
or persistent profiles, session continuity, clear results and scoped cleanup.
Remote View supplies the native desktop and human viewer. A direct desktop
link lets a person help in the same browser and then return work to the agent.

Choose it when these capabilities reduce client code, agent context or workflow
failures. A scripting workflow or direct CDP can remain the right choice for a
simpler or specialized task. See the [governing product contract](docs/dev/policies/0054-browser-product-contract.md).

Implementation and acceptance status live in [RUNBOOK](RUNBOOK.md).

Workstation candidates must include the built dashboard. `pnpm build:development-candidate` builds it before Cargo and stops if the frontend build fails. Installation and doctor reject missing or placeholder-only dashboard assets with `dashboard_build_incomplete`; rebuild the dashboard and then recompile the candidate. Rust-only compilation remains available for source development.

Browser mode inspection is read-only. Use `browser_discover` with category
`browser` and operation `mode`, then `browser_command` with the existing
`taskId` and action `mode`. The CLI equivalent is
`agent-browser --json mcp browser-mode <task-id>`. Service status and
`GET /api/service/status?projection=workspace` expose the same `browserMode`
evidence per browser. The rail SVG button opens mode details on hover, click
or keyboard activation and offers inventory refresh without selecting a tab.

CDP, No CDP and Unverified describe current original-process debugging posture.
Missing or stale evidence remains Unverified. Executable name and family are
reported without private paths or command-line arguments; unavailable version,
native control and authentication evidence remain unverified. This inspection
slice does not relaunch, duplicate, attach or transfer control. Session
conversion and CDP-free native input are tracked separately in #402.

## Sharing a profile between tasks

Use one named session and tab per task. When tasks deliberately need the same login and stored browser data, select the same durable profile so they reuse one browser. Give each task its own session name; address commands through that session rather than a global active tab.

Tab-targeted automation can run without either tab being physically visible. Serialize foreground desktop clicks, keyboard input and human control. Separate tabs share cookies, login/logout state and persistent site storage: coordinate account switches, logout and conflicting application changes. Choose separate profiles when independent state is required.

Close only the task's session. Closing one session must preserve its peers; the final session releases the browser. Do not delete the shared profile to clean up a task. If a site requires foreground execution, serialize that part of the workflow.

## Service integration reference

On Linux, ordinary reads such as `service resources` and `runtime list` can
trigger first-access migration. For offline inspection of a legacy file,
use `agent-browser service state validate --path /absolute/state.json --json`.
Even a rejected validation leaves the default store alone.

During automatic SQLite migration, a request refused before dispatch can
return `service_state_maintenance`. When the failure reports `no_effect` and
`retry_same_request`, wait for maintenance to finish and retry that request.
Use `agent-browser service status` to check progress. A lost connection alone
cannot establish whether an earlier operation ran.

For an unavailable store during `mcp read`, inspect `recovery.obstacle` and
follow `recovery.nextAction`. The diagnostic omits private storage paths.

MCP page actions retain the exact `taskId` returned by `browser_open`, including
when another browser profile has a task with the same session name. Missing or
conflicting task identity fails instead of selecting a peer or launching a
replacement. Name-only CLI routing still rejects ambiguous names.

### MCP browser tasks

If the client cannot call `browser_open`, configure its MCP integration with
the installed `agent-browser mcp serve` stdio command and reconnect to refresh
the catalog. Continue through the installed CLI while fixing integration.
Verify the client's callable tools; a direct server listing proves only server
advertisement. `pnpm smoke:mcp-supported-client` qualifies an explicitly pinned
installed candidate and skill through Codex without starting a model turn.

For Codex, register the installed executable in its MCP configuration:

```toml
[mcp_servers.agent-browser]
command = "agent-browser"
args = ["mcp", "serve"]
```

Use the reviewed absolute executable path when qualifying a specific candidate.
Restart the client connection after updating the executable or catalog. Keep
runtime and public-origin configuration on the server; ordinary task arguments
carry the profile, task key, URL and returned task ID.

Unknown command help fails with a concise typed error. Use `agent-browser runtime create --help` for focused profile creation guidance. Runtime creation returns a top-level record (`created`, `userDataDir`); workflow MCP text payloads use `success`, `data`, and `error`; JSON CLI failures use `success: false`, `error`, and `type`.

Call `browser_open` with `profile`, `profileMode: "persistent"`, `taskKey`, and `url` to create or reuse a named profile and open one independent task tab. Replay the same task key to return its current page and preserve edits without navigating again. Use the returned `data.taskId` on page actions such as `browser_snapshot`, `browser_click`, and `browser_fill`, then call `browser_close` with that task ID. Closing a task preserves peers, borrowed browsers, and persistent profile data.

Ordinary task commands refresh a stale, clean session snapshot before acting, preserving peer updates. Unpublished effects still require reconciliation; the command is never automatically replayed.

Choose `profileMode: "existing"` to require an already registered profile. Choose `profileMode: "disposable"` and omit `profile` for temporary work. Distinct task keys on the same profile receive distinct tabs in one healthy browser. Workflow results use the MCP text payload's `success`, `data`, and `error` envelope.

Authenticated Native viewer use records operator-journey acceptance for the selected installation after the browser owner confirms the exact target. Opening a link or preparing a route alone does not qualify; inspect `operatorJourneyReady` and its generation-bound presentation receipt in workstation status.

Human assistance defaults to `interaction: "interactive"`. The eye controls human input. The green arrow controls agent input independently. Read its state with `browser_control` operation `automation_status`. A human can toggle the arrow directly or instruct an agent to run `enable_automation` or `block_automation`. A blocked click has no effect. After the operator enables input, issue a fresh click. Observation and the native viewer remain available. With automation blocked, use a structured selector, text, URL or load-state wait to observe progress. JavaScript wait predicates can change the page and require enabled automation.

Call `browser_handoff` with `taskId` to focus the current page and obtain its durable authenticated HTTPS Remote View link. The MCP server completes the link using its configured `AGENT_BROWSER_PUBLIC_ORIGIN`, the public origin of this Agent Browser service. This differs from `AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN`, which locates the native desktop viewer. Set it in the process environment or the standard `~/.agent-browser/.env` (or `AGENT_BROWSER_ENV_FILE`). Explicit process settings take precedence. Restart existing MCP connections after changing startup configuration. A missing service origin reports `remote_view_public_origin_missing` with configuration guidance. Handoff preserves the task and current page.


After a verified local reboot, Service reconciliation expires proven previous-boot process claims and live attachments. It preserves registered profiles and checks current occupancy before reuse. A daemon restart alone leaves surviving browsers eligible for continuation. Legacy records without host proof may require verification.

For `service_job_lookup_interrupted`, submit the original profile query with current authorization. For `service_job_outcome_unknown`, check the original job and request IDs with the owning service before retrying. Reconciliation never repeats the external action.

On Linux, reconciliation can mark a legacy read-only profile lookup as interrupted when its recorded service host has exited. This requires matching request and job identities, no worker record and no conflicting completion evidence. It never repeats the lookup.

For a route-bound handoff, reconnect with the original link. A saved presentation receipt describes an earlier view. Wait for fresh `operatorVisible.state=ready` before claiming visibility. Passive reconnect cannot substitute another tab solely because its URL matches.

A compatible Remote View gateway can open an administrator handoff directly on its verified desktop generation. Browser focus and usage registration are unnecessary for this redirect. Opening the desktop alone does not record first human use.

The handoff URL resolves the current owned desktop and redirects to native Remote View authentication without a Dashboard login. The public locator remains read-only. A valid link whose target expired continues through native authentication to browser-owner recovery when the private gateway callback is configured. Keep the same opaque URL; missing callback configuration reports unavailability. A pending browser mode change does not block the same durable handoff while the exact original browser remains live. Reconnecting preserves the mode operation and does not close or replace that browser.

After human assistance, call `browser_continue` with the same `taskId`. It returns the task's current profile, browser, tab and URL without navigating again. Continue ordinary page actions with that task ID.

Retained-task recovery rechecks interrupted launch custody when the host is already running. Only proven process and profile absence settles that launch's occupancy; its history remains intact, and unproven absence still blocks replacement.

Unrelated session metadata updates do not block ordinary activity on an unchanged browser; admission checks the current browser identity and conflicting close operations atomically.

If the original browser close settled before its state publication was interrupted, reopening the same retained handoff can finish that original retirement. Recovery requires unchanged original browser/tab identity, fresh process and profile absence, and the original Native fence. It atomically records the settled physical close, preserves the logical task and its control authority, then uses ordinary browser recovery. It does not repeat the close or replay website input. Unknown effects, changed identity and unavailable Native readback remain blocked.

After a newly recorded retained-browser recovery, the original interactive handoff can keep its invitation and human control epoch. This requires the exact per-tab replacement mapping recorded with that recovery, completed original retirement and current launch custody. Missing legacy mapping, changed targets or ambiguous history remain refused; reopening a link does not turn a passive view into control or release the human hold.

## Hosted reconnect, rules and artifacts

The connected MCP catalog has 17 workflow tools. Discover actual schemas before
use; the source guide does not prove installed support.


Ordinary managed tasks support `browser_reconnect` operations `status` and `reconnect` without a hosted attachment. Status distinguishes retained metadata, an ended task (including `terminalReason: explicit_close`) and unavailable metadata, and returns a concrete fresh-facade command. Reconnect freshly observes the same retained task/page; it never opens a replacement browser, reopens a closed task or replays an uncertain request. Transport failures retain the sanitized cause and original request for inspection/reconciliation. Hosted lifecycle operations below keep their existing revision requirements.

`browser_reconnect` accepts taskId and operation status, disconnect, reconnect,
rebind, configure or reopen. All changes require requestId and expectedRevision
from current status. configure requires lossPolicy report_only or reopen; rebind
requires desktop with desktopId/generation. Status is metadata-only; reconnect
freshly verifies the retained process and Native assignment without launch.
BrowserUnreachable, positively absent BrowserLost and RebindRequired are distinct.
recoveryDesktop is nullable approved recovery intent. Default loss policy reports loss. Explicit reopen requires opt-in and no pending
uncertain effects: managed browsers reopen empty/blank without replaying history;
borrowed browsers require the app's fresh attachment and desktop proof and never
launch an app browser. Human control remains held. Results include reconnect
revision/state/lossPolicy/lastRequestId/observedDesktop/pending/automaticReplay:false.


When the original managed process is positively absent, explicit rebind may retain
an exact current ready desktop as approved recoveryDesktop. State stays
browser_lost: this records a future recovery destination, not a physical move,
connection or rewrite of the old browser binding. A subsequent explicit reopen
under lossPolicy reopen requires agent ownership and no pending effects. Only a
verified replacement on that approved target publishes its new physical binding
and clears recoveryDesktop. Live managed generation-changing rebind remains
capability-refused. PID-reuse absence is conservatively blocked. Borrowed reopen
still requires fresh app attachment/desktop proof and preserves any human hold.
This source contract's new recovery path still needs native custody qualification.

```bash
agent-browser --json mcp host-reconnect TASK status
agent-browser --json mcp host-reconnect TASK configure '{"requestId":"loss-policy-1","expectedRevision":0,"lossPolicy":"report_only"}'
```

`browser_policy` takes taskId and operation status, set_app, set_task, clear_app,
clear_task or override. Mutations require expectedRevision, actor and reason.
Policy version 1 contains deniedActions and artifactDestinations mapping a handle
to an absolute canonical existing directory. A task policy completely replaces
app defaults; clear_task restores them. Optional browser_open taskPolicy
uses that same v1 shape to bind an explicit task override before launch. Unrestricted tasks require no extra grant.
Scoped overrideAction/requestId returns overrideId for policyOverrideId on that
exact task/action/request/current policy, never to bypass human control or peers.
Pass policyOverrideId and requestId at the top level of the supported page tool
or browser_command; for example action fill with params selector/value.


Login input budgets use optional `maximumLoginSteps` in the existing task-operation capacity policy (default 32). Update it at runtime with the other three required capacity fields. Settled episodes can renew; unresolved input in any prior episode must be reconciled first. Native Saved Login `resolve({allowAcknowledgedResume:true,steps:[...]})` can extend a settled plan after fresh observation while preserving its acknowledged prefix. Supported control kinds, account/frame/process checks and no-replay rules remain enforced.

`browser_policy` also supports `override_capacity` with current `expectedRevision`, `actor`, `reason`, `scope: "app" | "task"` and `capacity: {activeLimit:256}`. Task settings override app defaults. Old grants archive automatically and resolve under identical exact task/action/request/current-policy checks. This is a working-set bound, not a permission ceiling or policy-document size optimization. Capacity updates preserve grants; effective permission-policy changes revoke both active and archived grants. Read `overrideCapacity` in status, or use `override_lookup` with `overrideId` to inspect an original without mutation attribution. Neither operation expands permission.

`browser_artifact` takes taskId, kind screenshot/download, handle and relative
name; download requires selector. Optional fullPage, requestId and policyOverrideId
follow discovery. It writes only to the authorized local handle, refusing path
traversal, symlinked destinations and existing files. Results contain local
artifactId/path/handle/name/result and publication not_requested. Publication and
private-content review remain separate from capture. Rules cover supported
routes, not unmanaged CDP or semantic website restrictions.

browser_close defaults to scope task. Explicit scope browser requires actor and
reason and refuses app-borrowed browsers or any peer task. Its supported managed
close reports fresh OS absence of the original process; full child-process residue
requires independent census. Refused or uncertain close never authorizes replay.

These contracts preserve the original app session, durable handoff and Native
viewer. Physical same-process relocation remains a provider gap tracked by
Remote View #578; metadata rebind is not a physical move. Keep the original browser
rather than substituting another profile or reopening it to simulate relocation.

## App-directed browser placement and handoff

An app can pass `hostBinding` to `browser_open` while retaining Agent Browser's
normal task and profile controls. Configure `AGENT_BROWSER_HOSTS_FILE` on both
its MCP transport and runtime host. It names a versioned JSON registry:

```json
{"version":1,"hosts":{"my-app":{"origin":"https://app.example.test","providerApplication":"my-app"}}}
```

The configured `AGENT_BROWSER_REMOTE_VIEW_APPLICATION` must match that host's
provider application. This selects the existing Remote View resource context;
it does not grant access to another application's assignments.

A configured hosted runtime leaves spare-desktop growth and retirement to the
app. Automatic pool maintenance also stays disabled while durable host bindings
remain, including after configuration is removed. Explicit browser tasks retain
their ordinary scoped close behavior.

```json
{"version":1,"hostId":"my-app","participantId":"worker-1","sessionId":"session-1","placement":{"mode":"required","desktop":{"desktopId":"<provider-desktop-id>","generation":1}}}
```

A required desktop must be currently observed in the configured provider pool.
Preferred placement uses `mode: "preferred"` with `desktop` and an ordered
`alternatives` array, and never falls back outside that list. A retained browser
on another desktop reports a conflict without moving or replacing it.

Hosted `browser_handoff` returns the configured app origin's opaque
`/agent-browser/handoff/<id>` URL without requiring a standalone
`AGENT_BROWSER_PUBLIC_ORIGIN`. The app must implement the resolver: validate
its exact participant, saved session, task and current native desktop binding,
then mount the existing authenticated Native viewer. Never substitute the
participant's latest session or use an acquire/launch operation while resolving.
The URL alone does not prove that an app resolver is installed or viewer-ready.
Standalone tasks keep their existing durable handoff behavior.

Use `agent-browser --json mcp host-task <task-id>` for a compact metadata-only
snapshot and `agent-browser --json mcp watch-host-task <task-id>` for an initial
snapshot followed by changed NDJSON events. The dedicated watcher checks only
SQLite/WAL metadata every 250 ms while unchanged, suppresses unrelated commits,
and never launches, focuses or reconciles browsers. Each connection has its own
`watchId` and monotonic sequence; reconnect starts with a full snapshot, not a
replay cursor. Terminate the watcher process for immediate disconnect; a broken
output pipe otherwise exits on the next emitted event. Recorded browser state,
viewer delivery, controller state and account authentication are separate;
metadata-only reads leave unobserved readiness explicitly unverified.

For a CDP-free sign-in task, call `browser_open` with `mode: "manual_login"`, a
named persistent profile, and the login URL. For example:

```json
{"profile":"canvacli","profileMode":"persistent","mode":"manual_login","taskKey":"google-login","url":"https://accounts.google.com/","serviceName":"canvacli","agentName":"codex","taskName":"Google sign-in"}
```

This opens a headed window on the configured native Remote View desktop without
CDP, a debugging port, or a debugging pipe. The same call returns `handoffUrl`
and requires `operatorVisible.state: "ready"`. Reuse the task key to retain the
login window. DOM/CDP actions and additional agent tabs are unavailable in this
mode. Authorized agents can instead use `native_capture` and `native_input`
through the existing Native owner when its current capabilities are ready.
Human takeover remains separate; these commands never return human control
automatically. The reported URL is the initial requested location
(`urlObserved: false`); desktop readiness and profile continuity do not verify
authentication.
To change debugging posture, discover `mode_convert` and review its explicit
replacement choices. A successful replacement preserves the logical task,
profile and original handoff while replacing the physical browser; unsaved page
state may be lost. Alternatively, explicitly close the task and reopen the same
profile in `automation` mode. Ordinary open never silently closes, replaces or
attaches to a browser in the other mode. Source/synthetic checks do not establish
installed Native readiness or authenticated site state.

The default MCP catalog contains 17 workflow tools: `browser_open`, `browser_navigate`,
`browser_snapshot`, `browser_click`, `browser_fill`, `browser_screenshot`, `browser_tab`,
`browser_handoff`, `browser_continue`, `browser_close`, `browser_control`, `browser_reconnect`, `browser_retention`, `browser_policy`,
`browser_artifact`, `browser_command` and `browser_discover`.
Page actions require `taskId`. Use `browser_tab` to list, create, select or close this
task's tabs; repeat a stable `tabKey` when retrying creation. Peer tabs stay outside
this scope. Use `browser_discover` for one advanced operation's argument schema,
then `browser_command` with `taskId`, `action` and page arguments in `params`.
Diagnostic and administrative discovery points to supported CLI/API operations.
Retired lease, recovery, repair and reset MCP tools are unavailable, including
through advanced dispatch. There is no legacy catalog mode. Contract metadata reports `mcpCatalog` and each named adapter's `mcp.available`; retained CLI/API contract names do not imply callable MCP tools.


Use the workflow tools directly. Agent Browser owns profile/session coordination;
Remote View owns the native desktop and viewer. Request advanced metadata only
when needed, and use the supported CLI/API for service diagnostics or maintenance.

### Attach and explicitly share an app browser

`browser_open` can borrow a currently running app browser instead of launching.
Supply `profile` (the existing profile name), `profileMode: "existing"`, the normal
attribution/task key and configured `hostBinding`. Omit `url`; attachment never
navigates, opens an initial tab, duplicates a profile process or resets work.
Add this `attachment` object:

```json
{
  "version": 1,
  "process": {
    "pid": 1234,
    "startToken": "<current-kernel-process-start-token>",
    "executablePath": "/opt/chromium/chrome",
    "browserFamily": "chromium"
  },
  "profilePath": "/absolute/canonical/app-profile",
  "cdpEndpoint": "ws://127.0.0.1:9222/devtools/browser/<browser-id>",
  "targetId": "<existing-page-target>",
  "sharedWith": []
}
```

The supported local adapter verifies the current process/start/executable,
canonical profile directory, CDP browser PID, existing page and current Native
assignment/window PID before publishing a task. Unsupported platforms or missing
CDP return a concrete capability error without launching. Use the app's native
browser tools when attachment is unavailable. A profile already on another
desktop stays there; supported alternatives are retaining it, selecting another
profile, or an explicit relocation operation when that capability is available.

The original app owns lifecycle. Closing/detaching an attached task preserves
its borrowed initial page and browser process; task-created tabs retain scoped
cleanup. Direct close of a borrowed page is refused. A missing borrowed browser
is reported rather than automatically reopened. The owner may explicitly set
`sharedWith` to exact `{hostId, participantId, sessionId}` recipients by replaying
its original attachment task. Each recipient attaches explicitly with its own
task key and app binding; it cannot change the owner's sharing list. Sharing does
not transfer termination or relocation authority. Metadata reports
`custody: "app_borrowed"`; capability presence is not readiness or account proof.


### Human takeover and return

Viewing alone does not pause automation. Use `browser_control` with `taskId` and
`operation: "status"` (or `view`) to read the current browser-scoped epoch. Ordinary managed tasks also support explicit `return` without an app-host attachment. Standalone return requires the current epoch, actor and reason, a verified original process and the same retained task/tab before and after fresh observation. Failed verification keeps human control and paused reads. `takeover` and `override` retain their hosted-app requirements. Passive `view` does not return an existing human handoff. Status is cooperative-control metadata; it does not grant authentication or prove physical browser ownership.
Explicit `takeover` requires `expectedEpoch`, an attributable `actor` and a
concrete `reason`. It blocks new mutations across supported MCP, CLI and Service
routes; optional `pauseReads: true` also pauses page observation/capture. Status
and return remain available. Control persists across disconnection and restart.

An eligible human-held, flight-clear `return` observes the exact retained target while ordinary automation stays paused, then commits agent ownership once. Remote View initializes only an exact observation scope for this signed read; it does not settle activities, advance pending mode changes, or admit other browser effects. A failed pre-commit observation leaves human ownership and the original epoch intact. Inspect status and use a fresh explicit return intent; never replay an uncertain request. Legacy journals, unresolved effects and existing awaiting-observation states keep their explicit reconciliation path.

`return` and deliberate `override` use the current epoch and attribution, then
freshly observe the same retained page before automation resumes. No automatic
return, browser replacement or website-effect replay occurs. Pending dispatched
work retains its observed or uncertain outcome; explicit `reconcile` addresses a
crashed request without repeating it. Override uses existing trusted operator
admission; attribution strings grant no authority. Unmanaged OS/CDP controllers
must cooperate with the current state. See the [control contract](https://github.com/CochranResearchGroup/agent-browser/blob/main/docs/dev/hosted-browser-control.md).

```sh
agent-browser --json mcp host-control TASK status
agent-browser --json mcp host-control TASK takeover 0 operator 'Assist with this task'
agent-browser --json mcp host-control TASK return 1 operator 'Continue after assistance'
agent-browser --json mcp host-control TASK reconcile 2 operator 'Observe terminal request' ORIGINAL
```

A terminal uncertain request can be reconciled on its exact owned task without
creating another human return. Supply its original request ID, current epoch,
actor and reason. The server freshly observes the retained target and checks
original browser/process custody plus positive dispatcher absence or PID reuse.
A terminal ordinary request such as `click`, `evaluate` or `check` can use a
terminal owner flight and matching producer completion while a shared supervisor
stays alive. Reconciliation verifies the current controller, epoch, process
and target. Control records `observed_uncertain_no_replay` and the original task
operation retains its historical outcome.

Status and `task_briefing` report `control.pendingOutcomes` with each
request's `dispatchScope` relative to the requested task. A terminal CDP
`check` or `uncheck` qualifies as `other_target` only when the original
completion and current process, epoch and distinct peer target all match.
`terminal_checkbox_dispatch` binds that proof to the requested task's
`tabId`, `targetId` and `processPid`. Uncertain Native or submission effects,
unverified identity and missing completion remain browser-scoped. Consumers
still verify current ownership and application-specific authority. Original
receipts retain their uncertainty and remain available for exact-task
reconciliation without replay.



## Installation

### GitHub Release Binary (recommended)

Download the native Rust binary from this fork's GitHub releases. Pick the asset
for your platform from the latest release, then put it on your PATH.

```bash
VERSION=v0.28.0
curl -L -o ~/.local/bin/agent-browser \
  https://github.com/CochranResearchGroup/agent-browser/releases/download/$VERSION/agent-browser-linux-x64
chmod +x ~/.local/bin/agent-browser
agent-browser install  # Check for installed Stock Chrome or configured Chromium StealthCDP
agent-browser install chromiumQ  # Optional preferred patched Chromium
agent-browser install doctor  # Check user-scoped binary drift and launch readiness
agent-browser install --with-deps --with-remote-view-privileges  # Linux RDP/Guacamole desktop setup
agent-browser install workstation --dry-run --json  # Preview source-free workstation payload
agent-browser install workstation --apply --json  # Install and reconcile a fresh Ubuntu workstation
agent-browser install workstation status --json  # Read the latest redacted upgrade transaction
agent-browser install workstation finalize --json  # Retire rollback only after accepted readiness review
agent-browser install workstation gc --dry-run --json  # Preview safe old-generation cleanup
pnpm test:wsl-windows-chromium-profile-live  # Validate WSL Windows profile writes when doctor says available
```

npm, Homebrew, and Cargo are not authoritative release channels for this fork.
Use GitHub release binaries or build from source.

### From Source

```bash
git clone https://github.com/CochranResearchGroup/agent-browser
cd agent-browser
pnpm install
pnpm build
pnpm build:native   # Requires Rust (https://rustup.rs)
pnpm link --global  # Makes agent-browser available globally
agent-browser install
```

### Isolated development runtime

Headless development validation does not require legacy RDP helpers. Explicitly configured native or required legacy presentation providers retain their own readiness checks. Older SQLite migration evidence remains authoritative and is read without replacing browser or profile state. Sealed development publication retains the source commit, tree and candidate manifest digest independently of the original build path. Unsealed binaries do not imply source provenance.

On the maintained Linux workstation, experimental source builds run beside the
production installation. They use the `agent-browser-dev` executable, separate
immutable generations and state, dedicated user services, and dashboard ports
4948 and 4949. A seeded `development-default` runtime lane uses fixed stream
port 4951. Build and activate a candidate without replacing or restarting
production:

```bash
pnpm build:dashboard
pnpm build:development-candidate
pnpm development-runtime:install
pnpm development-runtime:doctor
export AGENT_BROWSER_DEV_PUBLIC_OPERATOR_URL=https://agent-browser-dev.example.test
export AGENT_BROWSER_DEV_EXTERNAL_INGRESS_REVISION=<reviewed-ingress-revision>
pnpm development-runtime:provider-plan
pnpm development-runtime:provider-stage
pnpm development-runtime:provider-preflight
pnpm development-runtime:provider-apply -- --apply --defer-ingress
pnpm development-runtime:provider-scale-out -- --apply
pnpm development-runtime:provider-scale-in -- --apply
pnpm development-runtime:gc
pnpm development-runtime:skill-sync
pnpm development-runtime:skill-status
pnpm smoke:development-browser-launch
pnpm smoke:development-dashboard-auth -- --dashboard-url https://agent-browser-dev.ecochran.dyndns.org
```

Generated development ingress units do not bootstrap a service backend or runtime host. The dedicated supervisor owns startup, including the interval before it publishes its socket. An older ingress unit can race startup and leave a dashboard-owned host holding the lane port while the host unit reports `port_conflict`; preserve that process and its browsers until explicit supervisor recovery.

The development publisher installs `agent-browser-stable-time` beside the
generation binary and pins that path in the generated units and wrapper.
It uses the per-user StableTime client at
`~/.local/share/stable-time/current/stable-time` even when the browser wrapper
sets a development pseudo-home. Set `AGENT_BROWSER_STABLE_TIME_BINARY` to
select a different supported client. The runtime host delegates only the default
MCP configuration to the user's systemd manager when `/home` maps to the
overflow UID. StableTime still validates the configuration. An alternate MCP
configuration path remains in the host namespace and may fail its ownership
checks there.

Development runtime JSON status reports configured listener numbers under
`ports`. Service process identities remain under `units.*.mainPid`. Doctor
prints each configured port while separately verifying that its listener is
owned by the expected unit PID.

`agent-browser-dev install doctor` checks the selected development generation,
the exact launcher bytes and its configured dashboard port. Namespaced launchers
use their own installation binding. Missing or changed bindings require
republishing that development installation. When the existing native Remote View
environment variables are supplied during publication, the publisher retains
that binding across updates and doctor checks the selected provider's read-only
inventory. Provider inventory readiness does not prove visible pixels or input.

The development candidate uses the optimized Cargo `ci` profile and publishes
`cli/target/ci/agent-browser`. Reserve `pnpm build:native`, with full LTO and
one codegen unit, for the final production or release gate. The Cargo wrapper
defaults to eight jobs and automatically uses `sccache` and `mold` when they
are installed. Set `AGENT_BROWSER_CARGO_CACHE=off` or
`AGENT_BROWSER_CARGO_FAST_LINKER=off` for a deterministic one-command opt-out.
Run `pnpm benchmark:cargo-build-jobs` to repeat the isolated 4/6/8-job
comparison without deleting or reusing the shared Cargo target directory.

The development doctor also requires the shared root-owned
`agent-browser-lease-authority.socket` to be loaded, enabled, active, owned by
root, group-accessible through the `agent-browser` operator group, and mode
`0660`. Development services do not create a second authority daemon. If this
check fails, run the reviewed one-sudo `pnpm install:privileges -- --apply`
bootstrap before browser acquisition. The protected service has read-only home
visibility so it can prove an enrolled user-owned managed profile without being
able to modify that profile. Its only filesystem capability is
`CAP_DAC_READ_SEARCH`, which permits canonical identity and ownership checks
through mode-`0700` operator directories without granting writes. A healthy
rerun automatically migrates only the exact prior no-capability unit or
`ProtectHome=true` unit to this contract. Any other unit drift still fails
closed. If the home-visibility migration was interrupted by the prior
candidate-path rendering defect, a rerun recovers only when the unit names an
absent, well-formed banked generation and one valid retained generation is
uniquely proven. The retry candidate may differ from the interrupted candidate.
Normal privilege-installer reruns retain an exact ready authority generation.
To replace it with an explicit reviewed candidate while preserving protected
state, set `AGENT_BROWSER_LEASE_AUTHORITY_BINARY_SOURCE` and run
`pnpm install:privileges -- --apply --upgrade-lease-authority`. The upgrade
banks the candidate immutably and switches only the exact ready service unit.
Clients prove either the root PID 1 socket activator before service startup or
a root peer PID in the exact
`/system.slice/agent-browser-lease-authority.service` cgroup after startup.
Both states bind the same protected socket before any capability is sent. The
active service independently validates its banked executable before reading
the request; ordinary clients do not need access to the root process's
`/proc/<pid>/exe` link.

Dashboard static text assets negotiate gzip; successful hashed Next assets use immutable browser caching. HTML and dynamic APIs keep their existing freshness and authentication behavior.
If a dashboard startup script fails to load during an upgrade, the page reloads once.
If it still fails, use Reload dashboard to retry.

The dashboard labels this runtime `Development`, and its runtime manifest
reports `runtimeEnvironment: "development"`. The Cooper service inventory owns
the separate `agent-browser-dev` local and external ingress routes. Its isolated
presentation provider has six development-only route identities and listens on
local port 8093. It does not borrow production Guacamole routes.
Production `agent-browser install doctor` scopes daemon and runtime-host
multiplicity to the exact production socket namespace. A running
`agent-browser-dev` host therefore remains visible only to development tooling
and cannot create false production multiplicity drift.
The skill commands publish and verify guidance only inside the development
pseudo-home. They do not replace the shared user-scoped production skill.

On Linux, staged workstation migration can discard a process identity from a validated prior boot only when its browser row is missing and no browser projection or runtime-owner reference remains. A reused numeric PID is never signalled. Current-boot mismatches and uncertain boot evidence retain the existing migration checks.

Workstation upgrades bind the packaged Guacamole defaults extension hash to the web container configuration. Changed extension code therefore schedules recreation of that container during Compose reconciliation. This content change leaves the PostgreSQL and guacd service configurations unchanged; verify the served extension after applying an upgrade.

In embedded Guacamole text-input mode, clicking the remote display directs subsequent keyboard input into the browser. Opening the view leaves dashboard focus unchanged; synthetic mouse events cannot claim keyboard focus.

Plan 0158 external ingress evidence uses the manual **Plan 0158 External
Vantage** GitHub Actions workflow. Configure the protected
`p158-external-vantage` environment with `P158_DEV_HANDOFF_URL`,
`P158_DEV_DASHBOARD_USERNAME`, `P158_DEV_DASHBOARD_PASSWORD`, and
`P158_DEV_EXPECTED_IDENTITY_JSON`, `P158_DEV_PIXEL_MARKER_REGION_JSON`, and
`P158_DEV_VISUAL_FIXTURE_ATTESTATION_JSON` secrets. The attestation must name
the prepared fixture, assert synthetic-only content and private-field exclusion,
and bind its redaction receipt SHA-256. The marker region is an <code>x</code>, <code>y</code>,
<code>width</code>, and <code>height</code> rectangle over the externally
rendered remote pixels, and the identity's pixel hash is the prepared SHA-256
digest for that exact crop.
For scaled desktops, set `coordinateSpace` to `remote-view-display`: the rectangle
uses native desktop pixels, including browser chrome, while `sampleWidth` and
`sampleHeight` specify a fixed CSS-pixel crop centered inside it. The runner reads
Guacamole display geometry for both capture and input, and waits if the sample
does not fit. Preserve the independent expected PNG hash; never derive it from a
failed capture. `remote-view-iframe` retains its fixed iframe CSS coordinates.
The identity JSON supplies the exact
browser, Profile, session, tab, target, visible URL, page marker, and required
pixel hash. Dispatch the workflow with
the frozen campaign run ID, exact full candidate commit SHA, and one shared
RFC3339 UTC calibration start at least 30 minutes in the future. Two independent
GitHub-hosted clients authenticate without logging credentials, open and
reconnect the same handoff, capture browser and ingress evidence, and
produce one aggregate receipt. The default calibration mode runs for at least
20 minutes and records exactly 25 dashboard actions plus five same-handoff
reconnects per client against the same hash-bound start and end, giving C01 50
external actions and 10 reconnects. Each receipt records runner readiness and
lateness relative to the shared barrier. The
short readiness mode is not C01 calibration evidence. The lane has no retry or repair path. Individual
screenshots, videos, and receipts are retained for only one to three days and are not a
campaign freeze by themselves.
The runner never creates a raw browser HAR. It constructs a HAR 1.2 file from
filtered request metadata with headers, cookies, query strings, and response
content excluded at capture. Visual artifacts are permitted only for the
attested synthetic fixture.

Development presentation-provider status is included in the development
doctor. An absent provider is reported as unconfigured and remains nonblocking
for dashboard-only work. Once configured, exact namespace or manifest drift is
blocking. Set `AGENT_BROWSER_DEV_PRESENTATION_PROVIDER_REQUIRED=1` only for a
provider-backed acceptance run. Before staging, set
`AGENT_BROWSER_DEV_PUBLIC_OPERATOR_URL` to the reviewed public HTTPS origin and
`AGENT_BROWSER_DEV_EXTERNAL_INGRESS_REVISION` to its immutable Cooper deployment
revision or reviewed receipt ID. Both values are required together. The provider
manifest and route inventory retain their deterministic binding digest. The
loopback dashboard address remains a local diagnostic only and is never an
operator handoff. After a v2 provider is configured, read-only status and doctor
commands reuse the validated binding in its provider manifest when both
variables are absent. Initial staging and provider mutation still require the
explicit pair. Supplying either variable makes the invocation explicit, so a
partial pair fails and a changed pair is reported as drift.
Review the provider plan, stage its secret-free
artifacts, and pass preflight before using the explicit apply command above.
An installed v1 provider authority may cross this boundary only when its
loopback URL equals the new local diagnostic URL and every other provider
identity matches exactly. Staging and preflight recognize that state as an
additive upgrade, while status remains drifted until explicit apply writes v2
authority. Any other manifest drift remains blocking.
Ingress publication remains deferred until the provider-ready checkpoint.
Development provider readiness verifies that Guacamole serves the exact staged extension source. A stale loaded extension requires provider reconciliation even when containers are healthy.

Provider doctor success proves provider readiness; Service Status must also
report non-null `presentationCapacity` before capacity acceptance begins.
Elastic provider changes are explicit and one route per command. Scale-out
admits a fifth or sixth slot only when current memory, swap, load, and file
handle reserves permit it and the installed helper already proves exact,
idempotent route-session reclamation. Scale-in waits for cooldown and refuses any route
with browser, session, viewer, controller, acquisition, handoff, restoration,
or cleanup references. Ambiguous or partial effects are quarantined with an
exact development cleanup obligation. They never authorize production cleanup.

Cargo builds use resource-aware admission rather than a repository-wide
full-lifetime lock. The default policy admits at most two four-job builds while
preserving host memory, swap, CPU, and disk reserves. Under live system pressure
it can safely admit only one build until resources recover.

The stable `agent-browser-dev` command is an environment-owning launcher. It
selects the dev pseudo-home, socket, auth store, and a Linux-compatible browser
executable before executing the current immutable generation, so direct CLI
commands cannot silently fall through to production state or an incompatible
Windows browser manifest. Set `AGENT_BROWSER_DEV_BROWSER_EXECUTABLE` before
installation only when a different absolute executable has been reviewed.

Development service GC also requires positive development ownership before a
process can become a candidate. Global Xvfb, Chrome, or Agent Browser processes
that are absent from the isolated development ledger remain protected as
foreign or unknown. Run the three-cycle browser-launch smoke after every
development publication.

### Linux Dependencies

On Linux, install system dependencies:

```bash
agent-browser install --with-deps
```

For Guacamole and RDP remote viewing on Linux, include the one-time privileged
setup in the installer:

```bash
agent-browser install --with-deps --with-remote-view-privileges
```

This installs the `agent-browser` group, the root-owned narrow helper at
`/usr/local/libexec/agent-browser/agent-browser-privileged-helper`, and the
sudoers rule that lets members of that group configure RDP route users,
restart XRDP, and grant route-display access without repeated sudo prompts.
New route-pool users get an idle Openbox session that keeps XRDP alive without
starting a foreground terminal, so `remote-view open` can make the browser the
operator-visible window.
Routine workstation reconciliation preserves live XRDP desktops. Route-user
and credential changes take effect at the next login without restarting
`xrdp-sesman`, whose replacement cannot adopt an existing Xorg session.
After applying, open a new shell or run `newgrp agent-browser`, then verify
with `agent-browser doctor remote-view`.
When `--with-deps` is combined with `--with-remote-view-privileges`, the
remote-view privilege installer runs first so its explicit `sudo -v` boundary
authorizes the later dependency installation.
Re-running the command on an already-provisioned machine exits before any
privileged changes when the helper, sudoers policy, group, and membership are
already ready.

The `v0.28.0` release-candidate lane adds
`agent-browser install workstation`. It plans or installs the binary,
versioned support manifest, pinned local Guacamole Compose stack and schema,
protected generated PostgreSQL and route credentials, dashboard service,
runtime interlock, and PostgreSQL backup units without a source checkout or
pnpm reference:

```bash
agent-browser install workstation --dry-run --json
agent-browser install workstation --apply --json
agent-browser install workstation --dry-run --runtime-replacement-policy full-shutdown --json
agent-browser install workstation status --json
agent-browser install workstation recover --transaction-id upgrade-... --json
agent-browser install workstation finalize --json
agent-browser install workstation gc --dry-run --json
agent-browser install transactions list --json
agent-browser install transactions inspect --transaction-id upgrade-... --json
```

Every dry-run includes `serviceStateMigrationPreview`. It reads the current
Service State without writing and reports the exact added, changed, and removed
IDs by record class, candidate-led browser contamination findings, preserved
unknown fields, recovery-artifact compatibility, and the paths that apply would
use. Dry-run creates neither a backup nor a migration receipt. Apply stages the
same migration only after candidate preflight and a stable runtime census, then
records an exact backup locator, restore procedure, before and after digests,
summary, contamination report, and terminal migration receipt in the private
transaction artifacts. The default migration never deletes profiles, browsers,
sessions, displays, routes, leases, handoffs, principals, capabilities, runtime
owners, or lifecycle identities. Unknown successor fields and action types are
preserved without effect authority, so rollback readers can retain newer
terminal bookkeeping. An already advertised recovery action does not require
an upgrade merely to apply it.

If stale workflow startup recommends `handoff prepare` and it returns
`prepared=false` with `browserPresent=false`, no browser transfer candidate
exists. Do not attempt candidate attachment or repeat the same handoff. On Linux, inspect
`agent-browser install workstation --dry-run --runtime-replacement-policy preserve --json`
and follow its returned transaction plan. This read-only entry point checks
shared runtime custody before proposing effects. The missing local browser
manager does not prove peer browsers or unresolved effects absent; retained
handoff evidence, profiles and history stay preserved. Text output explains
this no-op even when the responding daemon predates structured recovery fields.

When you reapply the accepted workstation installation with the default
preserve policy, an exact match returns `already_selected` and the original
transaction. The installer leaves the dashboard and running browsers alone.
Run `agent-browser install doctor` to check current health. If the executable
matches but the requested configuration differs, `same-binary-configuration-plan`
reports the proposed settings without applying them.
For a reviewed candidate, the accepted receipt must also match the candidate
ID and artifact seal. If either is missing or differs, inspect the original
transaction before continuing.

Cooperative continuity remains the default replacement policy. The operator can
choose `--runtime-replacement-policy full-shutdown` to close owned sessions,
preserve profile directories and credentials, and start the candidate generation.
A dry-run reports `runtimeReplacementPlan`; optionally pin its `planDigest` with
`--expected-runtime-replacement-plan-digest`. Neither prior inspection nor a
warning acknowledgment is required. Open tabs and in-memory state are lost with
full shutdown. After the first close receipt, recovery moves forward through
transaction inspect and resume or recover. External, ambiguous and unproved
processes remain untouched.

The first apply uses one `sudo -v` authorization boundary for host preparation.
After that bootstrap, recurring workstation, route-user, XRDP restart, and
display-access operations use only the fixed root-owned helper through
passwordless `sudo -n`. A compatible installed helper is retained even when
its bytes differ from the newly bundled helper. Installed maintenance fails
closed instead of falling back to an interactive sudo prompt.
Route-user password reconciliation also bypasses PAM explicitly by selecting
the helper's advertised SHA-512 crypt contract. This prevents
`pam_gnome_keyring` from raising an unlock modal during unattended maintenance;
browser-profile `basic_password_store` remains a separate Chrome launch policy.
Before acquiring that authorization or staging the payload, the real-host
preflight requires at least 6 GiB of free disk capacity. JSON output exposes
`hostPlan.availableDiskBytes`, `minimumDiskBytes`, and `diskSpaceReady`.
On Linux, workstation installation converges the complete sealed binary, support
assets and managed services before acceptance. It also terminates older
user-owned installed MCP servers after selecting the new generation, with a
five-second grace period followed by exact-process force termination and a
five-second exit check. Runtime consistency takes priority over maintaining an
old MCP connection. Reconnect affected MCP hosts to start the selected server;
the installer cannot recreate their stdio connections. Current-generation,
isolated development and foreign processes are preserved. Install doctor exposes
`installedMcpClients` and fails when old clients remain or inventory is unproven.
Retirement targets and outcomes are retained in the private install transaction.
Forward recovery also reconciles MCP clients against the selected candidate.
Inspect latestTransaction.mcpClientPopulation for installed MCP process counts
before retirement and after acceptance or rollback. An observed zero means no
processes were found. Unavailable counts are null. A null after sample means
no final observation was recorded. Counts alone cannot prove reconnection.
The adjacent mcpClientRecovery report counts exact prior process births
still running the selected generation (returnedCount), exact survivors outside
that generation or confirmed exits, including unreaped processes
(needsAttentionCount), and uncertain outcomes such as PID reuse (unknownCount).
Null counts mean comparison was unavailable. Check the connection in each
affected MCP host and reconnect there if needed.
These observations do not test the host connection or restart clients.

Only an executing workstation writer delays a conflicting change. Renaming or
unlinking its executable does not release that custody. Stale PID diagnostics
do not establish writer custody or veto a valid request.

The workstation operator decides whether to upgrade. Warnings about live work
or incomplete observations are advisory and can suggest remedies; they never
veto a valid operator-authorized request. Use `agent-browser install workstation
live --json` to inspect what Agent Browser currently thinks is live. Unknown
observations remain explicit. This read-only command creates no upgrade, marker
or browser. Normal apply does not require a prior inspection or warning
acknowledgement.

Upgrade/drain marker files have no control-plane role. Installation, recovery,
finalization and takeover ignore old files without parsing or rewriting them,
and never create replacements. Durable transaction receipts and exact-process
execution checks remain available for truthful recovery and serialized writes.

Fresh install and upgrade use one durable transaction engine. Real-host apply
records two read-only runtime census rounds before it stages a candidate or
stops user units. The census joins service browser and
profile reservations, runtime-profile state, named supervisors, daemon and
process-instance evidence, bounded CDP browser and target digests, displays,
routes, streams, and durable handoffs. Missing, changing, or conflicting
evidence fails closed without replacing the selected generation. A successful
JSON report exposes `runtimeCensusTransaction`, the private transaction receipt
under `~/.agent-browser/runtime-adoption/transactions/` containing the census
digest and per-runtime classifications. Host prerequisites are reconciled
before ownership transfer. On the first transactional
upgrade from the legacy mutable layout, the installer seals the exact existing
binary, support tree, and user units as the rollback generation, then replaces
the stable binary and unit paths with generation-backed links. A conversion
failure restores the original files and selector before returning an error.
Unit types introduced after the legacy install remain inert until candidate
selection. On Linux, the installer repairs a daemon identity affected by this
controlled relocation only when its exact process start token and imported
binary digest match. If a census-proven browserless daemon does not finish
graceful shutdown, the installer force-stops only that exact verified daemon
process after the bounded grace. For a Linux idle daemon whose executable was
replaced after launch, the installer repairs the deleted proc-executable
identity only when the PID, start token, original path, and recorded executable
digest match the live inode exactly. For a schema-v1 live daemon with no owner
record, exact census evidence permits the candidate to create the first
receipted owner only after daemon revocation. The imported generation remains
the rollback target for candidate activation. Historical route, display, and
stream identifiers are scoped to their browser owner so provider reuse cannot
merge unrelated runtime candidates.
Verified orphan adoption maps process-observed Chrome, Chromium, Brave, and
Edge family labels to the canonical `chrome` engine while continuing to reject
Lightpanda and unrelated family evidence.
Its temporary candidate session is scoped to the upgrade transaction, so a
retry cannot reuse a candidate daemon left by an earlier failed transaction.
A source-runtime `handoff prepare` that returns the exact no-effect
`service_state_stale_revision` commit refusal is reloaded and replanned up to
two times inside the same transaction. Every other handoff failure remains
terminal, and repeated stale revisions still roll back to the selected old
generation instead of widening the retry.
If persisted browser health or tab validity lags a retained live browser after
rollback, upgrade bootstrap performs one read-only loopback CDP observation.
It accepts that evidence only when the recorded PID and process identity,
unique ready owner, active session, process digest, and exact target all still
match. The observation does not repair Service State or launch another browser.
If service projection metadata omits the runtime-profile name, orphan adoption
recovers it only from one runtime-state record with the same exact process
identity and DevTools browser endpoint; zero or multiple matches fail closed.
Cooperative and verified orphan runtimes move through receipt-bearing owner
generations; manual and external browsers remain preserved without effect
authority. The same atomic service-state transaction commits effect authority
to `~/.agent-browser/service/runtime-owner-registry.json`. New generations
merge that durable registry on every read, so a legacy dashboard or daemon
that rewrites `state.json` cannot erase candidate ownership during the shadow
interval. The sealed candidate is
selected only after every discovered runtime has a proven disposition.
Verified live browsers that have no session route remain preserve-only because
orphan resume has no safe source session to bind.
After an accepted upgrade, install and remote-view doctors keep an exact
ledger-backed `manual_preservation` session visible as the nonblocking
`active_runtime_manual_preservation` warning until its operator closes it.
When an exact old-generation daemon reports that the cooperative handoff
command is unavailable, apply verifies the recorded daemon executable, revokes
only that daemon's effect authority, advances the exact registry owner to an
orphaned generation, and sends the retained browser through the same process,
profile, endpoint, target, and logical-identity checks used for orphan
adoption. It never signals the browser process. If the transaction later rolls
back, that irreversible daemon revocation produces an explicit
operator-recovery state rather than a false old-owner restoration claim.
If that adds the `agent-browser` or `docker` group to the current user, the
command exits with status 75 and a `relogin_required` JSON state. Log out and
back in or reboot, then rerun the same apply command. With both groups
effective, apply starts the pinned stack, creates the two route users and
canonical Guacamole rows, opens distinct XRDP displays selected by readiness,
projects `guacamole:1` and `guacamole:2` into service state, and activates the
user services only after the final doctors pass.
The pinned Guacamole web app loads an agent-browser defaults extension. It
migrates each browser origin once to the `text` input method so existing and
new connections default to text input, then preserves later user-selected
input-method changes. Embedded viewers suppress both declarative autofocus and
the text-input controller's initialization focus call;
focus it explicitly when entering remote text. Standalone Guacamole keeps its
normal autofocus behavior.
The packaged container entrypoint copies the sealed extension template into
container-local writable storage before Guacamole generates its authentication
extensions. The immutable host generation remains read-only.
Host preparation includes `x11-utils`, ImageMagick, Tesseract, and a
path-scoped AppArmor policy that permits managed Chrome to create the user
namespace required by its sandbox on Ubuntu 24.04. The policy is required only
when the kernel enables AppArmor and restricts unprivileged user namespaces;
an AppArmor-disabled WSL kernel reports it as not required. The installer does
not disable the host restriction or add `--no-sandbox`. Final readiness recognizes
the pinned Compose Guacd container and the Chrome binary installed in
agent-browser's managed browser directory. Remote-view doctor reports the
managed Chrome sandbox policy separately and refuses live-gate readiness when
that policy is absent, inactive, or does not match the managed browser path.
Standalone doctor runs discover their helper scripts from the installed
versioned support root, so no checkout or ambient script-root override is
required.

Before a real-host upgrade enters effects, dry-run reports
`candidatePresentationPrerequisite` with `proofPhase=bootstrap`. It is ready
when one opaque durable handoff identifies an exact healthy browser process,
target, and unique current owner session that the staged candidate can adopt.
When old handoff aliases no longer name the current browser, bootstrap can
instead admit one exact retained RDP browser whose process, target, owner,
reattach recommendation, and an available ready route all agree. The staged
candidate may reattach that browser and issue a durable handoff receipt for the
independent operator-presentation axis. Installer reattach records its exact
transaction ID and revision for correlation; legacy admission metadata does
not block ordinary clients.
Recovery requalifies the current provider inventory immediately before route
reservation so a pre-transfer inventory error cannot survive after the exact
owner transfer completes.
A ready route, display, or old-generation presentation receipt is not required
at bootstrap because those replaceable resources must be reacquired and proved
by the candidate. Missing adoptable presentation evidence remains visible but
does not block deployment. Structured handoffs never fall back to stale session
labels when current owner evidence is missing.

On real-host apply, the installer starts the candidate dashboard backend on
the second port after the stable ingress port and stages it in the ingress
registry before runtime transfer preparation. The shadow remains backend-only while every
old-generation cooperative lane completes handoff prepare. Only then does a
no-browser `stream status` bootstrap start the transaction runtime host, so old
prepare and candidate mutation phases never contend for Service State. After
runtime transfer reaches candidate readiness, apply commits the executable-bound
candidate after its own live manifest is healthy. Operator-presentation
readiness remains separate and may converge later. Resolving an opaque durable
handoff through the selected candidate records that exact generation's
presentation receipt without changing backend custody. `agent-browser dashboard ingress commit --expected-revision
<revision> --handoff-id <id>` remains an explicit recovery command for a ready
receipt that was recorded before automatic selection completed.
The file-based `--evidence <presentation-evidence.json>` form remains available
for externally receipted integrations. The
stable ingress continues serving the selected backend while that proof is
pending. Reconciliation then quiesces only the generation backend, runtime
interlock, and backup timer. It starts the managed candidate backend on the
next port, atomically moves ingress from the shadow endpoint, and stops the
shadow process. If reconciliation fails, it restores each previously installed
unit and authenticated ingress receipt to its exact prior state and writes a
private diagnostic receipt to
`~/.agent-browser/convergence/workstation-last-failure.json`.
Before transaction acceptance, the installer rewrites the runtime-host lane
manifests for the selected executable, reloads the user units, and completes
an identity-bound supervisor takeover. It retires only the exact selected
unsupervised host, starts `agent-browser-runtime-host.service`, and requires a
fresh census to prove that the supervisor PID, selected ingress, executable,
configured stream ports, and sole production runtime-host listener agree. The
workstation transaction retains coordination metadata through this step. It
becomes accepted only after the supervised single-runtime state is established.
Duplicate-profile pressure and executable drift in an inactive optional
session supervisor remain visible as install-doctor advisories, but they do not
fail workstation route reconciliation. Drift in an active supervisor remains
blocking.
Before Compose can recreate Guacamole, reconciliation compares the protected
PostgreSQL password with any retained database container. If they differ, it
updates only the protected password entry, keeps the file private, and leaves
the database unchanged. It also reuses the retained Compose project label so
the existing containers are reconciled in place. A retained container without
a usable password or project label fails closed.

#### Terminal workstation shutdown

Use `agent-browser install workstation shutdown plan --json` to discover the
exact browser IDs, runtime processes, and workstation units. Give each
browser an explicit disposition with repeatable `--preserve <browser-id>`
or `--close <browser-id>`, then review and save that plan as private JSON.

```bash
browser_id='reviewed-browser-id'
plan_dir=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/agent-browser-shutdown.XXXXXXXX")
plan="$plan_dir/shutdown-plan.json"
(umask 077; agent-browser install workstation shutdown plan --preserve "$browser_id" --json > "$plan")

# Review the saved plan and substitute its digest.
digest='reviewed-plan-digest'
agent-browser install workstation shutdown apply --plan "$plan" --expected-digest "$digest" --json
```

Apply requires the saved plan's `digest` and has one 30-second attempt budget.
Preserve ends Agent Browser task control while verifying the original process,
CDP endpoint, and occupied profile. Close requires exact managed browser
ownership. The receipt records browser, profile, authority, machinery,
listener, and legacy coordination observations. Retry with the original plan
and digest to reconcile a partial operation. An unconfirmed browser close
must be resolved by fresh physical observation before the operation can finish.

Native Remote View remains independently owned. Missing or ambiguous physical
identity, unsupported runtime-host coordination, or a protected claim that
must be released by its holder appears as a blocking plan finding. Active user
units also block apply because a stop request cannot be bound to the reviewed
systemd invocation. Workstations without active managed user units can retire
eligible, exactly identified local processes.

`agent-browser install workstation status --json` reports the selected and
candidate generations, migration dispositions, blockers, admission state, and
terminal result without exposing private paths, endpoints, or profile evidence.
For incremental observations, run
`agent-browser install workstation --apply --json --progress-json 2>install-progress.jsonl`.
The same option is available on `candidate install --apply --json`; its observer
starts before reviewing and hashing the sealed candidate and continues through
the workstation transaction. Artifact verification and install authority are unchanged.
Stdout remains one terminal JSON report. Stderr receives newline-delimited
`agent-browser.workstation-install-observation.v1` records at one-second
intervals while stderr is writable, with an initial observation. Normal observer
completion emits a final observer record. Each record
identifies the current invocation or transaction phase. `heartbeat` means the
observer is alive; only `lastProgressAt` identifies durable work progress.
Observations neither update a transaction nor extend its validation deadline.
A successful apply adds a terminal `progressEmission` receipt with delivery state and
`applyElapsedMs` for this workstation apply invocation, excluding builds.
Slow or failed stderr output has a bounded 250-millisecond finish wait and a
reported delivery failure; it does not stall or undo the installation.
An apply failure retains the existing terminal error report and exits the observer
with the process; it need not emit a final observer record or delivery receipt.
Inspect the durable transaction for its final phase.
The option requires both `--apply` and `--json`.

The latest transaction includes `phaseStartedAt`, `phaseElapsedMs`,
`lastProgressAt`, `deadlineAt`, `deadlineScope`, and `progressObservedAt`.
The deadline applies to runtime-host convergence; it is not a build-time budget.
`lastProgressAt` is the last durable checkpoint, while `progressObservedAt`
is the time of this status read. Reading status never invents a heartbeat.
Older transactions report a null phase start and elapsed time when their
recorded evidence cannot identify the current phase start.
Each final validation doctor has a 45-second command timeout and at most four
attempts separated by two seconds. A command timeout returns immediately with
`post_commit_validation_command_timeout` rather than retrying a stalled command.
Legacy migration preserves an inert, unbound session whose profile row is
missing by materializing a persistent placeholder profile. The placeholder
restores referential identity only and grants no principal authority. A missing
profile referenced by a principal, work capability, browser, or tab still
blocks before commit. A stale tab with an already-invalid `browser_missing`
handle may likewise retain its evidence through an inert `not_started` browser
placeholder and a released system-session placeholder. Terminal orphaned or
released remote-view evidence can use the same inert placeholders when any
retained process identity is confirmed absent and it has no active viewer,
controller lease, or existing session binding. A historical controller epoch
does not count as current controller authority after the controller lease is
absent. A registered principal binding
at or behind the unique retained owner generation remains non-effect-capable
reconciliation evidence until a live exact process is established. A unique
unbound legacy owner remains historical identity. Effect-bearing references
still block.
When a live selected runtime host predates boot-epoch persistence or was
observed on a prior boot, guarded apply re-observes its exact process, socket,
generation, and binary and CAS-refreshes that same ingress identity before
staging the candidate. Ambiguous or changed identity still blocks.
A new operator-requested apply creates its own coordinated operation. Old
marker files and unrelated historical failures neither select a prior operation
nor require automatic recovery before that request. To continue a particular
unfinished operation, inspect its durable receipt and explicitly select its
`resume` or `recover` action. A committed ownership transfer remains forward-only;
its actual effects cannot be described as rolled back. Recovery checks the
selected payload and exact runtime targets and preserves the recorded history.
If that committed generation's dashboard remains staged, exact-transaction
workstation recovery can promote its observed healthy managed backend under the
original active installation custody before repeating physical selection proof.
It does not create an authenticated presentation receipt.
Live-work observations remain advisory throughout.
`agent-browser install transactions list|inspect` are read-only. Guarded
`resume`, `rollback`, and `close` require the exact transaction ID, current
revision, candidate generation, and `runtimeCensusDigest` shown by inspect.
Pass `none` when that field is null:

```bash
agent-browser install transactions resume --transaction-id upgrade-... --expected-revision 7 --candidate-generation 0.28.0-... --census-digest <sha256> --json
agent-browser install transactions rollback --transaction-id upgrade-... --expected-revision 7 --candidate-generation 0.28.0-... --census-digest <sha256> --json
agent-browser install transactions close --transaction-id upgrade-... --expected-revision 9 --candidate-generation 0.28.0-... --census-digest <sha256> --json
```

Every mismatch fails compare-and-swap without changing the selected generation
or Service State. `close` is limited to a proven zero-effect terminal record.
For mixed-version safety, the active ledger uses an older-reader-compatible
failed terminal state and terminal result. The precise candidate-era record is
retained as a private terminal-detail artifact, and the close checkpoint keeps
zero-effect history distinguishable in newer list and inspect output. A legacy
`closed_zero_effect` enum advertises one exact guarded `close` action to
normalize that record.
Rollback after generation and state commit restores the exact state snapshot
and previous selector or enters typed operator recovery. There is no inferred
latest transaction and no broad force-unlock operation.
After an unrelated failed upgrade preserved its old generation, a later selected installation can prove readiness through current evidence. On Linux, `currentSelectionEvidence` reports validation of the sealed payload hashes, stable selector, live dashboard manifest and accepted journey, and exact host boot, process, executable and socket identity. A failure retains its diagnostic reason. Active operations serialize their writes; uncertain history retains explicit recovery actions, and historical records are preserved.

Its `readiness` object separates `payloadReady`, `selectedGenerationReady`,
`runtimeConvergenceReady`, `upgradeTransactionState`,
`dashboardIngressReady`, `operatorJourneyReady`, and `rollbackReady`. Overall
`ready` remains false while a transaction is incomplete or a
deployment axis is unproved. `operatorJourneyReady` is reported independently
and does not block installation readiness. An accepted generation retains rollback authority for 24
hours. Generation GC then finalizes the accepted transaction automatically
after rechecking the locked ledger. The transaction remains durable history,
but no longer pins every generation it names.
Once the transaction is `old_generation_retirable`, `rollbackReady` remains
true after reviewed GC removes that obsolete rollback generation.
`agent-browser install workstation gc --dry-run --json` previews old-generation
cleanup. A later explicit `--apply` retains the selected generation, the
immediately previous healthy rollback generation, and exact live-process,
named-supervisor, active-transaction, and open-rollback references.
GC also retains the latest transaction's old payload while rollback readiness
requires it, including failed terminal history. Older terminal history alone
does not pin payloads; finalization still relinquishes rollback authority.

For a reviewed rollback generation outside an accepted upgrade transaction, use
`agent-browser install workstation retain-generation <id> --reason "reviewed rollback" --dry-run --json`, then repeat with `--apply`.
The explicit hold hashes the sealed payload and prevents generation cleanup until
an explicit `--release --apply` for that same ID. Preview release with
`--release --dry-run`. Both operations require a reason; neither changes the
selected generation, runs cleanup, or attests health or upgrade acceptance.
GC rechecks held payloads under the workstation lock before effects and refuses
changed or malformed retention evidence. Released receipts remain available.

`agent-browser install workstation reconcile --json` runs the same lightweight
maintenance authority as the installed interlock timer. It reconciles route
users through the non-PAM helper, applies only identity-proven unattended
process and profile cleanup, finalizes eligible retention, and removes
unreferenced sealed generations. It does not reinstall Chrome, recreate
Guacamole, quiesce user units, or restart the dashboard. Repeated failures use
bounded backoff and become a typed incident on the third consecutive failure;
ambiguous and reviewable resources remain untouched. The authenticated
dashboard summarizes steady-state multiplicity, protected, reclaimable, and
unowned RSS, cleanup obligations, retention results, monitor freshness, and
blocking reconciliation incidents from the same receipts. Reconciliation also
repairs already-terminal rollback records that contain candidate-only fields,
while preserving their full detail privately. It never applies that projection
to active or operator-recovery transactions.
`agent-browser install workstation backup --json` performs the same protected
PostgreSQL backup operation used by the installed timer.

This release-candidate branch remains a release no-go until its disposable
Ubuntu install, reboot, restore, full CI, and release-artifact gates pass.

### Install Doctor

Use `agent-browser install doctor` after upgrading a user-scoped install or
changing custom browser manifests. It does not launch Chrome. It checks the
`agent-browser` command on `PATH`, the running executable, the pnpm global
package binary when pnpm is available, the current workspace binary when run
from a checkout, and the no-launch `launchConfig` readiness view.
It also runs a no-launch service-status probe and, on Linux, reports
remote-view privilege helper readiness. For a workstation payload, it verifies
the installed binary, controller assets, Guacamole manifest, and Guacamole
files against the SHA-256 provenance recorded during installation. The
`runtimeMultiplicity` report separately counts the dashboard process, runtime
hosts, legacy per-session daemons, and executable generations. Until the
single-host migration is complete, legacy daemons are reported as typed drift
without changing or terminating them. During a bounded upgrade, each accepted
runtime host must match its recorded PID, process start token, binary hash,
generation, and socket identity.

```bash
agent-browser install doctor
agent-browser install doctor --json
```

The doctor reports drift when the command on `PATH` does not match the pnpm
global package binary or the current workspace binary, and it reports launch
readiness problems when `chromiumQ` is selected without a ready
executable or manifest. Structured observations with `severity: "warning"`
remain visible but do not make doctor exit nonzero. A quiescent historical
supervisor is advisory; a supervisor with active-process or stream evidence,
startup failure, executable drift, port conflict, or unavailable status remains
blocking.

### Maintainer Release Validation

Before creating a release, maintainers can validate the release workflow without side effects by manually running the `Release` GitHub Actions workflow with `dry_run` set to `true`. The dry run builds all platform binaries, verifies the expected artifacts, and skips GitHub release creation.

After installing or replacing a release candidate binary locally, run
`agent-browser install doctor`. Treat any nonzero result as an install drift or
custom browser readiness issue before calling the candidate validated.

Release diagnostics must also show `runtimeLifecycle.ready=true`, steady
multiplicity after any convergence window closes, a fresh reconciliation
receipt, no missing cleanup obligation, no blocking repeated-failure incident,
and no unexplained retained generation. The selected generation plus one
healthy rollback generation inside its retention window is the only expected
two-generation disk state.

### Updating

Upgrade to the latest version:

```bash
agent-browser upgrade
```

For this fork, prefer replacing the binary from the latest GitHub release. The
legacy `upgrade` command may still know about upstream package-manager installs,
but those channels are not authoritative here.

### Requirements

- **Chrome** - Install Stock Google Chrome through your operating system or configure Chromium StealthCDP. Agent Browser does not download Chrome for Testing or select browser testing caches. No Playwright or Node.js required for the daemon.
- **Rust** - Only needed when building from source (see From Source above).

## Quick Start

```bash
agent-browser open example.com
agent-browser snapshot                    # Get accessibility tree with refs
agent-browser click @e2                   # Click by ref from snapshot
agent-browser fill @e3 "test@example.com" # Fill by ref
agent-browser get text @e1                # Get text by ref
agent-browser screenshot page.png
agent-browser close
```

Command help is local and read-only: `agent-browser service --help` and
`agent-browser service -h` succeed without starting a browser or changing
Service State. Unsupported commands and subcommands return typed errors.

### Traditional Selectors (also supported)

```bash
agent-browser click "#submit"
agent-browser fill "#email" "test@example.com"
agent-browser find role button click --name "Submit"
```

## RDP Remote-View Quick Start

In Diagnostics → Selection, Focus requests native focus for the exact current owned tab. Missing, foreign or stale targets require a workspace refresh. Requests on one desktop stay ordered; feedback reports pending, accepted or unconfirmed requests, not independently observed physical focus.

After a successful Chat inspection, choose **Record as accepted** or **Record as rejected** to add your judgment to Activity. The entry retains the original workspace, browser, task, tab, profile, run, packet hash, evidence references and reviewer; observation prose and ledger paths stay out of Activity. Recording executes no suggested action and does not establish readiness or authority. Return to the original selection to review its result. An opposite verdict appends a correction; repeating the current verdict adds nothing. Activity keeps its existing 500-event bound, session-scoped Clear and opt-in Persist setting. With Persist off, reviews last only for the current page; unavailable browser storage is reported rather than described as saved.

In the default browser workspace, open a tab’s SVG overflow menu or use its
context menu (Shift+F10) for Properties and Copy URL. Properties shows supplied
origin and purpose alongside current browser, profile, desktop, URL, title and
status. Descriptive names are not identity proof.
Copy URL copies the task URL without creating a handoff or changing selection.

The tab Properties dialog shows authoritative profile retention as **Throwaway** or **Durable**, and displays a recorded tab creation time even when original attribution is missing. Historical attribution that was never recorded remains unrecorded. Edit **Profile name** and choose **Save name** to change its display label, or choose **Make durable** to retain a throwaway profile across tasks. Both operations preserve the profile ID, browser data directory and open tabs. Promotion removes eligibility for disposable-profile cleanup; normal tab and browser idle policies still apply. If a save cannot be confirmed, refresh the inventory before retrying.

Close Tab confirms one managed task before requesting its exact target through the
existing browser owner. It requires authenticated dashboard access and current
profile permission to close any tab. Cancelling sends no request. A confirmed
close preserves peer tabs; closing the final owned tab also closes its browser.
If close cannot be confirmed, refresh inventory and inspect permission before
trying again.

Share prepares the exact existing task through the public handoff helper and
shows its opaque native link in Handoffs. It preserves the selected peer and
does not navigate the task. Use the small Handoffs rail control to reopen the
panel, then copy or open the same link through existing Remote View authentication.

Handoffs shows compact task, profile and link-status rows. Search at the top
filters instantly by task, profile, session, creator or link ID, ignoring case.
Inspect expands full context, timestamps and independent link/tab lifetimes;
Copy and Open reuse the opaque link. A failed refresh retains the last reported
records. Unavailable inventory is distinct from an empty list.
The drawer expands on wide screens. Sort by task name, creation time or link
expiry using the column controls. Inactive links are amber and hidden until
Show inactive is enabled; an expired task can still have an active link.
Selecting another tab on the same browser desktop preserves the connected
viewer while the owner focuses the tab. A failed focus is reported separately.
Remote View owns the human viewer and its input controls.

Icon controls expose hover help. A task without a native desktop uses its
available browser stream; otherwise it reports desktop availability separately
from a missing tab.
The browser rail lists current browsers and their tabs. Session labels arrive
independently. A partial inventory keeps previously observed windows and shows
their observation time. A confirmed closure removes the row. The daemon owns
session attachment and tab expiry.
The dashboard reads the rail projection on startup and again three seconds
after each completed read. Opening Handoffs loads retained links separately.
Selecting a browser with a known desktop starts its native Remote View
connection immediately. Exact tab focus runs independently on that desktop.
If its signed request expires, the dashboard retries once while the same tab is selected.
If the route is missing, the dashboard requests the selected task's handoff.
Use Reconnect to desktop on a failed tile. It retries the selected connection
and shows Connecting while the viewer loads. Refresh browsers in the toolbar
updates the rail inventory.
Search matches displayed tab labels and URLs, excluding embedded document payloads.
The browser rail reports Remote View sign-in separately from dashboard sign-in. An authentication failure asks you to sign in to Remote View, an access denial asks you to check account permissions, and a service failure reports unavailable inventory. Sign in through your deployment's existing Remote View access, then refresh browsers; the requested selection is preserved.

Native window reads refresh in one background worker. Initial reads can remain
unverified until it completes; cached samples retain their elapsed age and failed
refreshes do not establish presence. These observations never renew tab lifetime.



Policies opens link lifetime controls for a retained record. Choose Perpetual or
a finite duration in seconds; the finite window starts when saved. This leaves
tab lifetime and unused retention unchanged. Expired links remain revoked.

Tab inactivity and unused retention have separate saves in Policies. Tab expiry
uses the task's last activity; unused retention starts a new wait-for-human window
when saved. Choose finite seconds or keep the unused task until used. A current
wait appears as Awaiting use; Inspect preserves the original first-use timestamp.
The owner observes inactivity through StableTime. Once observed, the window
survives restart. Legacy records start a fresh window at their first observation.

Delete link asks for confirmation and revokes only the selected link. Its browser
and tabs stay open; Cancel has no effect. Unconfirmed deletion keeps the record
visible and offers refresh guidance without an automatic retry.

When a selected tab is temporarily absent from a dashboard inventory refresh,
the dashboard preserves that tab's identity and waits for it to reappear before
enabling its view or controls. It does not rewrite the selection to another tab
based only on an incomplete inventory.

Use `remote-view open` when an operator must see or control a browser through
RDP or Guacamole:

```bash
agent-browser --json remote-view open https://example.com/secure \
  --service-name codex --agent-name Codex --task-name "Review secure page" --origin-kind agent \
  --runtime-profile operator-review \
  --browser-build chromiumQ \
  --view-stream-provider rdp_gateway
```

Require `operatorVisible.state` to be `ready`. Give the operator only the
returned `handoffUrl`, shaped as `/remote-view/<handoff-id>`. Reopen that same
URL after route, display, or viewer changes so agent-browser can reacquire the
current provider route. Normal resolution adopts the exact retained browser. If
its recorded CDP target ID expired during an owner transfer, passive resolution
requires verification of the original target. A matching URL is insufficient. It does not
navigate, open a replacement target, relaunch the browser, or change providers.
The dashboard stays on the durable URL and waits for a matching authenticated
presentation generation before rendering.
Recovery retains the known route and display when current-boot browser ownership
matches, even if presentation records are pending or orphaned. Physical display
ownership and visibility are verified before the view becomes ready.
The durable handoff sidecar keeps the highest recorded presentation generation
when an older service writer saves stale state, so concurrent runtime updates
cannot erase newer ready presentation evidence.

The route must supply `publicOperatorUrl` for the authenticated dashboard
origin. If it is absent, the open does not return a durable handoff URL. Agent
Browser never rewrites `providerExternalUrl` or a raw Guacamole origin into a
dashboard-only `/remote-view/<handoff-id>` path.

Do not hand off `providerExternalUrl`, a raw Guacamole URL, or any URL under
`routeBinding`. Those URLs describe the current provider connection and can
expire when the route changes. Software clients should use
`requestServiceRemoteViewHandoff()`, which returns only `handoffId` and
`handoffUrl`.

After resolving a stored handoff, pass the response to
`deriveServiceRemoteViewHandoffResumeIntent()`. It returns the exact caller
labels, retained browser and session route, runtime profile, target, URL, and
valid `serviceTabHandle` without exposing provider URLs or profile paths. Run
diagnostics with that handle, then pass the diagnostics response to
`classifyServiceControlPlaneAuthority()`. Continue with read-only probes when
it reports `observation_only`; allow input or navigation only when it reports
`effect_capable`.

See the [RDP remote-view handoff guide](docs/src/app/remote-view/page.mdx) for
the complete agent, operator, reconnect, and troubleshooting workflows.


## Application capability discovery

Use the installed skill's [family discovery helper](skills/agent-browser/references/family-discovery.md)
to match an application and requested goal against a local catalog. The result
links identity options, methods, guides, constraints and scoped readiness
evidence. It surfaces ambiguity before browser launch. Use SiteGuide discovery
for a known site and task when the catalog has no matching capability.

For two workspaces sharing an email, follow the
[identity routing guide](skills/agent-browser/references/family-identity.md).
Check the requested product experience and permissions with
[method selection](skills/agent-browser/references/family-method.md).
To add coverage, follow the
[family development workflow](skills/agent-browser/references/developing-automation-families.md).

Use [readiness reports](skills/agent-browser/references/family-readiness.md)
to check the evidence for each workspace and method. Follow
[maintenance](skills/agent-browser/references/family-maintenance.md)
to compare results and [corrections](skills/agent-browser/references/family-correction.md)
to verify a repair before reusing it. When moving to another installation,
[transfer the reusable procedures](skills/agent-browser/references/portable-family.md)
and qualify the receiving workspace separately.

In the dashboard, open **Profiles and SiteGuides** and select
**Automation Families**. Load a catalog and the corresponding preference
file to inspect a route. Save preferences to a private file and reopen it
to check the change. The same file works with the skill’s identity router.
Open **Maintenance** to trace grouped failures to scoped evidence and
[prepare a reversible schedule change](skills/agent-browser/references/family-maintenance.md#configure-or-restore-a-schedule).
Apply the downloaded file with the skill CLI and reload the new readback.

Use the [Claude web connector guide](skills/agent-browser/references/claude-connectors.md)
for inventory, OAuth setup and verification of a hosted read.

The [ChatGPT conversation guide](skills/agent-browser/references/chatgpt.md)
covers single submission, completion and interruption. Check the
[advanced capability inventory](skills/agent-browser/references/chatgpt-advanced.md)
for unverified features before choosing a route.
Use the [plugin guide](skills/agent-browser/references/chatgpt-plugins.md)
to connect a custom MCP server or qualify a hosted read. A connection status
check ends at inventory.
For [custom GPTs and Projects](skills/agent-browser/references/chatgpt-resources.md),
verify access in the selected workspace and use a stable reference to distinguish duplicate names.
For a single user, keep both private files in
`$HOME/.local/state/agent-browser/automation-families/chatgpt/` and use
[the local lookup example](skills/agent-browser/references/family-discovery.md#locate-a-local-catalog).
Confirm account and workspace separately from any Project name.
Use [conversation recovery](skills/agent-browser/references/chatgpt-recovery.md)
for an interrupted turn and [artifact verification](skills/agent-browser/references/chatgpt-artifacts.md)
for an approved document critique.

## SiteGuides and website routines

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

For sign-in, start with the [authentication skill family](skills/agent-browser-auth/SKILL.md).
It routes Google and Microsoft sign-in, browser passwords, LastPass, local
ASBA methods, Auth Receipts and second factors. Resume the existing task and
verify the account and workspace in the destination application. Each method
requires support in the selected deployment.

Follow explicit user/service authentication instructions and use available authorized stored credentials through their supported private channels. Keep each username/password pair together. Auth Receipts supplies the generic discovery, approval and private-login workflow when a more specific authorized path is unavailable; it is not a prerequisite for every login. See [authentication paths](skills/agent-browser/references/authentication.md#choose-an-authentication-path).

Read-only `task_retirement` inspection can freeze the current receiving identity after explicit control reconciliation. This does not acknowledge the original input or relax actual retirement, credential approval or private-use checks.

For Auth-managed login, use capability-aware `discover_credentials({ query, accountHint })`. Empty legacy caller scopes do not imply an empty credential source.
Missing authority, unavailable or partial sources, complete no-match results and
personal/company account choice remain distinct holds. Source recovery belongs
to Auth Receipts; saved-password fallback requires the exact owned Native target
and input readiness before selection.

`connectHostedAuthHelper()` uses standalone Auth Receipts by default. Owner setup
selects Auth's verified SDK candidate at
`${XDG_DATA_HOME:-~/.local/share}/auth-receipts/client/current`; Bots is not required.
Use Auth's client-only candidate builder for installation preparation. Private
`AUTH_RECEIPTS_DISCOVERY_FILE` configuration stays inside its trusted SDK. Missing
or incompatible SDKs report installation diagnostics without legacy fallback.
An explicit `installationRoot` is a diagnostic override, not required per task.
The retained legacy callback playbook below is separate from owner-login methods.

For an ordinary browser login, read Auth's `auth-receipts://guides/login-orchestration` resource before asking for a phone number or mailbox address already held by connected services. Both connected Auth helpers expose `discoverLoginChannels({tenant, smsSuffix, emailHint, im, mail})`, forwarding only to the verified Auth SDK. It composes read-only IM/Mail MCP account metadata and bounded source evidence into destination proposals with provenance; it cannot authorize, arm, send, consume or submit input. Keep the original task/request, qualify fresh receiving state and use Auth's normal owner decision. Missing SDK support reports `auth_channel_discovery_unavailable` and requires installation repair, without an alternate client or private-store fallback.


Unattended applications use the distinct `connectEnrolledAuthHelper` export from
`@agent-browser/client/hosted-auth-helper`. Supply explicit `discoveryFile` and
`operationContext` with operationId/recoveryId UUIDs and the exact
taskId/browserId/profileId/tabId/origin/controlGeneration binding. Auth's verified
`createEnrolledAuthClient` validates enrollment and that current context; no
CODEX_THREAD_ID or Codex-discovery fallback is used. Both adapters provide the
same private owner-login methods and unknown-attempt guards. Missing enrolled SDK
support is an installation prerequisite, never a reason to borrow a caller or
read connection/credential contents. Source support does not enroll or install
an unattended consumer.


For new owner-authority requests, import `createOwnerLoginPlaybook`,
`createOwnerTotpContinuation` and `createOwnerNumberMatchingContinuation` from
`@agent-browser/client/login-playbook`. Supply the connected Auth client as `auth`,
trusted SiteGuide routines as `browser`, and durable metadata `checkpoints`.
Owner login takes service/account intent, exact target and operation identity,
then discovers bounded records and preserves owner review before private use.
Routine metadata must carry the current task/profile/browser/tab/generation;
missing or changed evidence holds rather than being filled with caller guesses.
TOTP can start after SSO without a password request. After password use, pass the original request ID so Auth can bind an account-less factor screen to that exact attempt. The helper requests the factor through Auth's observed continuation action. If several factors match, `factor_choice_required` retains bounded issuer/account/source labels alongside each record ID. Select a returned `recordId` and resume the same checkpoint; the helper does not guess or repeat discovery. Number matching follows an
existing private attempt; an ordinary caller cannot supply a number or decision.
All factories retain original request custody and independently verify identity.
`reconcile: true` on owner login is readback-only and requires an existing checkpoint.

Before private use is attempted, owner login may renew a typed `plan_stale` hold caused by owner-review delay. Renewal requires complete, unchanged guide, control, expected-state and task/profile/browser/tab bindings with the same receiving generation. The fresh plan is validated and durably saved against the original request before dispatch intent. Missing or changed proof stays held; attempted or unknown input never renews a plan or creates replacement approval.

After durable owner waiting, the playbook receives the Auth decision before private use. An Auth-issued approved unused permission may start a new use window for the same request and scope. The helper saves that permission reference and deadline, then freshly validates the original receiving plan before input. The original caller intent stays unchanged; attempted, uncertain, changed or unpersisted authority remains held.
Qualified receivers may return bounded `browserActionEvidence` v1 for protected
input and submission acknowledgement. It is separate from verified authentication
and never authorizes another use, even when no browser input was attempted.

Use `test:owner-auth-source` with reviewed `AUTH_RECEIPTS_SOURCE`, `RECEIPTS_SOURCE`
and `AUTH_RECEIPTS_SDK_SOURCE` for actual-source synthetic qualification;
`test:owner-auth-chrome` adds real Chrome/synthetic HTTPS operation evidence.
Source tests do not prove installed owner, native accessibility or provider success.

### Retained legacy callback checkpoints

Private login composition is available through
`@agent-browser/client/login-playbook`. Supply existing SiteGuide routines, the
trusted shared auth-helper connection and a durable metadata checkpoint store.
It persists submission custody and reconciles the same request after an unknown
result. See the routine guide below for observer privacy requirements and current
helper/provider qualification gaps.
For retained legacy inspection, the historical SDK adapter entry is
`@agent-browser/client/hosted-auth-helper` and `connectHostedAuthHelper()`.
It verifies the installed candidate and loads its supported private SDK without
returning bearer material. New credential workflows use the owner factory above. Retained legacy callbacks
keep their original issuer and may not create replacement owner requests. The caller's Codex work ID differs from the receiving browser
`taskId`; the producer freezes the exact task/profile/browser/tab independently.
Choose configured account/source/origin metadata through `list_accounts` and the
existing source owner. A browser profile name is not a credential reference.

After human completion or an uncertain result, call
`login.advance({...originalOptions, reconcile: true})` with the same durable
checkpoint. This is readback only: it cannot create a replacement request,
retrieve credentials or repeat private input. Independent current principal and
native safety proof must release capture before the SiteGuide verifies company.
Missing safety stays held; expiry and revocation are not renewed. A failed login
can retire as `helper_attempt_released` only with trusted durable evidence that
protected input was never attempted, or independent proof that every current
protected field is empty, plus fresh clean-login/native safety. The latter never
erases a recorded password/factor attempt. Keep
its checkpoint and unknown input history; the playbook sends no further
input. A subsequent operation is a separately selected attempt under its task
authority. The default Agent Browser MCP catalog is unchanged.

The trusted hosted receiver sequences observed identifier/password states and
configured private MFA callbacks. Remote View delivers exact-owner native input;
recognized popups can receive one guarded Escape before fresh hit-tested submit.
A current, exact identifier match is preserved without clearing or retyping.
Password and factor fields still require their normal private replacement checks.
Unknown dismissal or input acknowledgments cannot replay. Receiving ports stay
inside the trusted host, while software and agents consume the same public
routines. See [the routine guide](skills/agent-browser/references/playbooks.md)
for discovery, binding, safety and real-provider qualification boundaries.

Task tab listing attributes live popup opener chains. Private login continuation
checks new task-owned destinations for the intended account/company while
preserving peers and pre-login tabs.
For a delayed login, resume the original episode. A changed verification
failure can trigger a new `onUpdate` callback with the failing component
and code. Repeated observations of the same cause stay quiet. A callback
acknowledgement alone cannot establish human approval or application access.

When service authentication runs share a sign-in, keep a separate `runId` for
each task and use `journeyId` only to correlate their progress. Read
`journeyRole` through `service_authentication_run_status`. Only the owner can
submit input. Resuming a waiting run can retire an earlier, definitely expired
run that the service proves never started browser work. Pending effects hold
the journey. Cancel your own run to detach. Each peer verifies access on its own
tab without raising it. A conflicting workspace leaves the current journey intact.
The registry includes BILL and QBO starter guides. QBO uses the same verification
and login APIs with its own controls and realm identity; browser login does not
establish QBO OAuth/API readiness. Validate starter selectors before real use.
Use prepareLogin and validatePlan to freeze reviewed guide/control evidence
before private input. Changed controls produce adaptation_required with no
submission. Validate proposed guide versions through a candidate registry and
publish them through ordinary reviewed source changes.
The login client requires prepareLogin and validatePlan. After reviewing changed controls, pass a freshly prepared plan as reviewedPlan to advance with the same options and retained guideId. It validates the replacement against the current task before saving it and retains the helper request/action. Reviewed guide content may change under that retained identifier through the candidate registry. A typed pre-input helper refusal can be retried only after exact-request inspection proves approved state with no started or input-attempt timestamp; a lost acknowledgement never permits retry.

Password preparation also requires a masked password input.
The collectPosts routine reads a reviewed Reddit feed with item/page/scroll
budgets and normalized IDs, titles and links. Verified no-results is distinct
from malformed or unproven empty extraction; incomplete coverage returns partial.
It shares the task interface and leaves ranking and research policy downstream.

A SiteGuide describes website states and receiving identity checks. Agents and
software invoke the same routines in an existing browser task. Discover the
focused interface with `browser_discover({category:"playbooks"})`, then request
one operation's schema. The default MCP tool count stays unchanged.

Run login verification through `browser_command`:

```json
{"taskId":"<existing task>","action":"playbook","params":{"operation":"verify_login","guideId":"bill-session-v1","accountRef":"<expected account>","organizationRef":"<expected company>"}}
```

A result distinguishes `completed`, `waiting`, `adaptation_required` and `failed`.
Verification reads only bounded identity predicates and state markers, performs
no credential submission, and preserves peer tasks. A stale observation or
changed target cannot produce completed verification. `maxObservationAgeMs`
sets a 1 through 60000 millisecond observation window; the default is 10000.

For deterministic clients, `@agent-browser/client/playbooks` exports
`createPlaybookClient(callTool)`. Connect it to the existing MCP client's
`tools/call`; use `inspectGuide`, `listGuides` and `verifyLogin` with the same
opaque taskId used by an agent. See [the routine guide](skills/agent-browser/references/playbooks.md)
for the JSON definition and software example.

Set `AGENT_BROWSER_SITEGUIDE_DIRECTORY` on the MCP server process to a directory
of reviewed `agent-browser.siteguide.v1` JSON files, named by guideId. This is
server configuration, not a browser/profile override. Each file is bounded to
64 KiB and identity fields never read password values. The bundled BILL guide
is a starter template, not live-site qualification; use observed controls and
fixtures to validate its selectors before relying on it for an account.

## Commands

### Core Commands

Button clicks deliver normal pointer input, including pointer-down account
menus. Read back the page state after dispatch to verify the result.

```bash
agent-browser open <url>              # Navigate to URL (aliases: goto, navigate)
agent-browser click <sel>             # Click element (--new-tab or --capture-clipboard-write)
agent-browser dblclick <sel>          # Double-click element
agent-browser focus <sel>             # Focus element
agent-browser type <sel> <text>       # Type into element
agent-browser fill <sel> <text>       # Clear and fill
agent-browser press <key>             # Press key (Enter, Tab, Control+a) (alias: key)
agent-browser keyboard type <text>    # Type with real keystrokes (no selector, current focus)
agent-browser keyboard inserttext <text>  # Insert text without key events (no selector)
agent-browser keydown <key>           # Hold key down
agent-browser keyup <key>             # Release key
agent-browser hover <sel>             # Hover element
agent-browser select <sel> <val>      # Select dropdown option
agent-browser check <sel>             # Check checkbox
agent-browser uncheck <sel>           # Uncheck checkbox
agent-browser scroll <dir> [px]       # Scroll (up/down/left/right, --selector <sel>)
agent-browser scrollintoview <sel>    # Scroll element into view (alias: scrollinto)
agent-browser drag <src> <tgt>        # Drag and drop
agent-browser upload <sel> <files>    # Upload files
agent-browser screenshot [path]       # Take screenshot (--full for full page, saves to a temporary directory if no path)
agent-browser screenshot --annotate   # Annotated screenshot with numbered element labels
agent-browser screenshot --screenshot-dir ./shots    # Save to custom directory
agent-browser screenshot --screenshot-format jpeg --screenshot-quality 80
agent-browser pdf <path>              # Save as PDF
agent-browser snapshot                # Accessibility tree with refs (best for AI)
agent-browser eval <js>               # Run JavaScript (-b for base64, --stdin for piped input)
agent-browser connect <port>          # Connect to browser via CDP
agent-browser --session work handoff prepare
agent-browser --session <candidate> handoff resume --source-session work
agent-browser --session work handoff finalize
agent-browser stream enable [--port <port>]  # Start runtime WebSocket streaming
agent-browser stream status           # Show runtime streaming state and bound port
agent-browser stream disable          # Stop runtime WebSocket streaming
agent-browser desktop capture --browser-id <id> # Capture one service-bound desktop PNG receipt
agent-browser desktop locate --browser-id <id> --locator-id <id> # Locate deterministic desktop candidates
agent-browser desktop prompt observe --browser-id <id> --prompt-profile-id p110-external-prompt-v1 # Observe the synthetic external-prompt fixture
agent-browser desktop interact --browser-id <id> --controller-lease-id <id> --operation-id <id> --recipe-id <id> --service-name <name> --agent-name <name> --task-name <name> # Run one guarded synthetic recipe
agent-browser service state validate --path /tmp/candidate-state.json --json # Validate exact state bytes with this installed executable
agent-browser candidate status --json # Inspect advisory candidate, coordinationLedger, and workstation state without effects
agent-browser candidate inspect --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --json # Validate explicit candidate inputs
agent-browser candidate build --repo-root . --artifact-class fast_iteration --dry-run --json # Preview an isolated candidate build without compiling
agent-browser candidate build --repo-root . --artifact-class production_shaped --apply --json # Build and seal one clean-source release-profile artifact without installing it
agent-browser candidate test --repo-root . --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --suite-revision <commit> --selection candidate-kernel --dry-run --json # Preview exact provider-free candidate testing
agent-browser candidate install --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --dry-run --json # Validate exact sealed bytes without creating a transaction
agent-browser candidate install --binary ./agent-browser --manifest ./candidate-manifest.json --input-closure ./executable-input-closure.json --sealed-artifact ./sealed-artifact.json --apply --json # Explicitly install the sealed bytes through the production workstation transaction
agent-browser candidate recover resume --transaction-id upgrade-123 --expected-revision 7 --candidate-generation generation-123 --census-digest none --json # Resume one exact retained workstation transaction
agent-browser candidate coordinate queue --request-id queue-123 --candidate-id candidate-123 --artifact-id seal-123 --expected-revision 4 --expected-fencing-generation 2 --json # Queue one exact competing candidate without touching a runtime
agent-browser service status          # Show service control-plane and configured service state
agent-browser service watch           # Poll service health until interrupted
agent-browser service reconcile       # Refresh persisted browser health and route definitions
agent-browser service resources       # Inspect correlated daemon, browser, and display processes
agent-browser service gc              # Dry-run conservative resource cleanup candidates
agent-browser service gc --apply --review-token <token> # Apply reviewed resource cleanup
agent-browser service prune-retained  # Preview retained closed-tab and inert-browser cleanup
agent-browser service prune-retained --orphaned-profiles # Preview orphaned custom profile cleanup
agent-browser service prune-retained --display-allocations # Preview retained display allocation cleanup
agent-browser service access-plan --login-id canva # Inspect broker routing before browser work
agent-browser service profiles        # Show retained profiles and allocation state
agent-browser service profiles <id> diagnose # Join current ownership, process, lock, readiness, and presentation evidence
agent-browser service profiles <id> repair --capability-file <path> # Plan exact-profile repair without effects
agent-browser service profiles <id> repair --apply --plan <path> --session-name <route> --capability-file <path>
agent-browser service profiles <id> reset --scope runtime --capability-file <path> # Plan a data-preserving runtime reset
agent-browser service profiles <id> reset --scope authentication --target-service-id <id> --capability-file <path>
agent-browser service leases          # Inspect principal-scoped profile lease authority and recourse
agent-browser service sessions        # Show retained service session records
agent-browser service browsers        # Show retained browser health records
agent-browser service tabs            # Show retained service tab records
agent-browser service monitors        # Show retained service monitor records (--summary, --failed, --state)
agent-browser service monitors run-due # Run due active service monitors now
agent-browser service monitors pause <id> # Pause a noisy monitor
agent-browser service monitors resume <id> # Resume monitor checks
agent-browser service monitors reset <id> # Clear reviewed monitor failures
agent-browser service monitors triage <id> # Acknowledge monitor incident and clear reviewed failures
agent-browser service site-policies   # Show configured service site-policy records
agent-browser service providers       # Show configured service provider records
agent-browser service challenges      # Show retained service challenge records
agent-browser service cancel <job-id> # Cancel a queued, waiting, or running service control job
agent-browser service acknowledge <incident-id> # Mark a retained incident acknowledged
agent-browser service resolve <incident-id>     # Mark a retained incident resolved
agent-browser service activity <incident-id>    # Show a retained incident timeline
agent-browser service trace                     # Show related service trace records
agent-browser service jobs            # Show recent service control jobs
agent-browser service incidents       # Show grouped retained service incidents
agent-browser service remedies        # Show active browser, monitor, and OS remedy groups
agent-browser service remedies apply --escalation monitor_attention # Apply active monitor remedies
agent-browser service remedies apply --escalation browser_degraded # Enable retry for degraded browsers after review
agent-browser service remedies apply --escalation os_degraded_possible # Retry faulted browsers after host inspection
agent-browser service events          # Show recent service events
agent-browser mcp serve               # Run the MCP stdio server
agent-browser mcp resources           # List read-only service resources for MCP adapters
agent-browser mcp read agent-browser://incidents
agent-browser mcp read agent-browser://profiles
agent-browser mcp read agent-browser://sessions
agent-browser mcp read agent-browser://browsers
agent-browser mcp read agent-browser://tabs
agent-browser mcp read agent-browser://monitors
agent-browser mcp read agent-browser://site-policies
agent-browser mcp read agent-browser://providers
agent-browser mcp read agent-browser://challenges
agent-browser mcp read agent-browser://jobs
agent-browser mcp read agent-browser://events
agent-browser close                   # Close browser (aliases: quit, exit)
agent-browser close --all             # Close all active sessions
agent-browser chat "<instruction>"    # AI chat: natural language browser control (single-shot)
agent-browser chat                    # AI chat: interactive REPL mode
```

Native date inputs use YYYY-MM-DD. Filling an editable date emits input and
change events; invalid dates and non-writable date inputs return errors.


`candidate build --dry-run` reports the exact isolated build plan without
writing state or compiling. Build apply requires explicit `--apply`, claims one
exact request, invokes Cargo through `scripts/ci/cargo-safe.sh`, derives the
executable-input closure from compiler dep-info, and seals immutable artifacts
below `cli/target`. It does not install or mutate either runtime. A
`production_shaped` build requires clean source. Repeat `--feature` for selected
features. Supply reviewed build-affecting environment values as
`--reviewed-environment-input <name=sha256>`; the current raw value must match
the digest and is not recorded. A failed claim is retried only with
`--retry-failed-operation <exact-operation-id>`; its claim and any partial
sealed directory are archived first.
Use `--recover-active-operation <exact-operation-id> --apply` only when the
claim's recorded owner PID is no longer live. The abandoned claim and partial
sealed directory are archived before a replacement build starts.

`candidate test` validates the exact sealed artifact and requires the suite
revision to match the source checkout. Repeat `--selection` to choose from
`candidate-kernel`, `candidate-build-adapter`, and `candidate-cli`. Dry-run
returns join, reuse, or start advice without creating state. Explicit apply
runs only those provider-free suites with isolated HOME, runtime, temporary,
Cargo, log, and receipt paths below `cli/target`. Exact active runs join, and
only a successful hermetic receipt with terminal cleanup proof is reused. The
command does not launch a browser or touch either installed runtime.
An abandoned run is recoverable with `--recover-active-run <exact-run-id>
--apply` only after its recorded owner PID is no longer live; recovery archives
the active claim before a replacement run starts.

Repeating `stream enable` with no port, port zero, or the current port returns the existing stream status without replacing its listener. A different explicit port fails; disable streaming before changing ports.

Failed browser launches and non-success service jobs are also written to the
append-only user-scoped forensic journal at
`~/.agent-browser/service/failure-journal.jsonl`. Private browser-launch records include a fixed `details.phase` label for validation, process/endpoint startup, protocol initialization, CDP connection, target discovery, active session or download policy. Raw private launch errors remain redacted; an unknown outcome still requires readback before another attempt. The authenticated dashboard
adds observations for failed Guacamole loads, unusable handoff links, CDP feeds
that connect without delivering frames, and dashboard actions that fail before
the service can create a job. Read recent privacy-bounded records with
`GET /api/service/failures?limit=100`. Authenticated dashboard clients report
external-only failures to `POST /api/service/failure-observation`; this route
rejects raw URLs and handoff IDs. Failure records contain causal identifiers,
runtime and boot epochs, typed codes, bounded redacted summaries, and no page
content, credentials, headers, bearer material, or query strings.

New failure records include producer buildIdentity: package version, source revision and tree state, binary digest, and a verified matching support generation. Missing identity is explicit; historical records remain unchanged. Identity is captured from the producing executable, so a later selected generation cannot rewrite the cause history. Child access denials also preserve the failed comparison in `failure.subject` and journal `details.childAccessEvidence`: hashed expected and observed subject/connection identities, identity assurance, permission checks, policy revisions, and the deciding source function. Use the returned request ID to join the failure record and its recommended repair action. Raw client identities and connection identifiers are excluded. An explicit access-plan runtime profile stays selected even when it is not yet cataloged; automatic selection cannot substitute another profile, directory, readiness record, or retained browser.

Dashboard fetch-failure elapsedMs measures time until fetch resolves or rejects; delayed journal delivery does not inflate it. The client rounds the wire value to nonnegative whole milliseconds so the integer-only receiver accepts high-resolution browser timings.
The primary connection batches image acknowledgements and checks fresh ownership before each write. Slow ownership reads run off the dashboard asynchronous workers so they do not block unrelated requests.

Failure records first enter private pending files in
`~/.agent-browser/service/failure-journal.pending/`. On Unix, the record and
directory entry are synced before returning. A background writer projects
pending records into the journal and recovers them at daemon startup without
resubmitting requests. Journal contention defers projection; queue pressure
retains disk custody. Replay checks occurrence identity and content before
retiring pending files. Readback reports `pendingRecordCount` separately from
projected records and process-local delivery counters. Persistence failure
reports `custody_failed`; it never establishes durable custody. Journal reads wait up to 250 ms for a concurrent writer, then report lock
contention if it persists. Host power-loss durability and non-Unix
directory persistence require separate platform validation. The dashboard retains up to 4,096
privacy-bounded same-origin status, resource, tab, and runtime-health read
failures per document and submits them after a later valid recovery response.
Any overflow is represented by an explicit delivery-gap occurrence.

`close --all` is intentionally global and cannot be combined with an explicit
`--session`. Use `agent-browser --session <name> close` for one session. If a
daemon is unreachable, global close signals it only when its recorded process
identity still matches; ambiguous metadata is preserved and reported.

`handoff prepare` writes a private proposal with process, profile, endpoint,
target, and owner-generation evidence. The old daemon stays effect-capable.
Run `handoff resume --source-session <old>` in the candidate session to attach
observation-only, revalidate the retained browser, and atomically commit the
candidate owner. Then run `handoff finalize` in the old session to relinquish
its browser connection and stop it. Use `handoff abort` in the old session for
a pre-commit failure. Use `handoff rollback --source-session <old>` in the
candidate session after commit; it restores the old owner at a new generation
and preserves the browser. A verified ownerless browser can use the same resume
command without a prepared proposal. The local publisher also inventories
active named supervisors, runs this transaction around executable replacement,
and finalizes only after its candidate validation succeeds.

Transactional retry recovery may add
`--logical-browser-id session:<original>` when a failed orphan adoption retained
a different source-session alias. The candidate rejects the hint unless the
current service session and browser records bind that alias to the exact
logical browser.

Service mode is the persistent control plane for long-lived automation. It keeps profile, session, browser, tab, monitor, job, incident, event, site-policy, provider, and challenge state aligned across CLI commands, the HTTP API, MCP resources/tools, and the dashboard. Agents should include `serviceName`, `agentName`, and `taskName` when available so multi-service work remains traceable. The normal service request is identity-first: ask for a tab or browser action, target site or login identity, and the owning service, agent, and task. agent-browser selects or reuses the managed profile and browser, serializes CDP work through the queue, and records the state needed for debugging. Service profile records and profile allocation rows include `targetReadiness`, a no-launch readiness view for target services. Built-in Google and Gmail targets without authenticated evidence use headed stealth Chromium and report attachable unknown readiness; only an effective CDP-free policy reports `needs_manual_seeding` and recommends detached `runtime login`. Once a managed profile lists the target in `authenticatedServiceIds`, readiness changes to `seeded_unknown_freshness` and access-plan no longer treats first-login seeding as a required manual action. Access-plan responses also include `monitorFindings` and `decision.monitorAttentionRequired` when an active `profile_readiness` monitor is faulted for the requested target identity. When a matching active `profile_readiness` monitor is due or never checked, access-plan sets `monitorFindings.profileReadinessProbeDue`, fills `decision.monitorRunDue`, and recommends `run_due_profile_readiness_monitor` before the caller trusts the profile. Use an explicit managed runtime profile when you know where the needed login state lives; use `--profile <path>` only when bringing an external profile is part of the contract.

### Service-Owned Desktop Capture

Capture one fresh PNG from the operating-system desktop that contains an
existing service-owned browser:

```bash
agent-browser desktop capture --browser-id browser-123 --json
agent-browser desktop capture --browser-id browser-123 --max-bytes 8388608 --json
```

Desktop capture accepts two command-specific options:

| Option | Meaning |
| --- | --- |
| `--browser-id <id>` | Required retained service-owned browser identity |
| `--max-bytes <bytes>` | Optional positive PNG byte cap; default 4 MiB, maximum 16 MiB |

> **Experimental:** P110 PoC 1 is source-only. It has no live RDP or Guacamole
> acceptance and does not prove that an installed runtime contains the feature.

The service resolves the browser to one exact ready view stream, route, and
display allocation. Callers cannot provide a display name, Guacamole URL,
provider URL, output path, crop, or input option. The default byte cap is
4 MiB, and the hard maximum is 16 MiB.

The JSON response contains `context`, `frameReceipt`, and `imageBase64`.
`frameReceipt.retention` is `ephemeral`, and `frameReceipt.persisted` is
`false`. Treat `imageBase64` as sensitive workspace data. The base64 PNG
exists only in the immediate response. It is not
written to service state, jobs, events, incidents, logs, or disk. Text output
shows receipt metadata and omits the image bytes.

This command is distinct from `agent-browser screenshot`. `screenshot`
captures page content through the Chrome DevTools Protocol (CDP). `desktop
capture` observes the full bound desktop, including browser-external prompts
that CDP cannot see. PoC 1 performs observation only. It does not locate
controls, recognize images, move the pointer, type, or solve challenges.

HTTP clients send `action: "desktop_capture"` to `POST /api/service/request`.
MCP clients can use `service_request` or the dedicated `desktop_capture` tool.
Software clients can call `requestServiceDesktopCapture()` from
`@agent-browser/client/service-request`. Every ingress enters the same queued
service action and returns the same response fields.
HTTP and software-client requests should include `serviceName`, `agentName`,
and `taskName`; unauthenticated HTTP requests require all three attribution
labels.

Contract discovery can prove that the runtime supports `desktop_capture`. It
does not prove that one retained browser has a ready route and capture
provider. Only a successful response for that `browserId` proves current
workspace readiness.

### Deterministic Desktop Location

Run one registered locator profile against a fresh service-bound desktop
frame without producing any pointer or keyboard input:

```bash
agent-browser desktop locate --browser-id browser-123 --locator-id p110-control-v1
agent-browser desktop locate --browser-id browser-123 --locator-id p110-control-v1 --max-candidates 4 --include-visualization --json
agent-browser desktop locate --browser-id browser-123 --locator-id cloudflare-turnstile-v1 --json
agent-browser desktop locate --browser-id browser-123 --locator-id hcaptcha-checkbox-v1 --json
```

| Option | Meaning |
| --- | --- |
| `--browser-id <id>` | Required retained service-owned browser identity |
| `--locator-id <id>` | Required registered deterministic locator profile |
| `--max-candidates <count>` | Optional candidate cap; default 8, maximum 32 |
| `--include-visualization` | Include a response-only annotated visualization in JSON |

> **Experimental:** P110 PoC 2 is source-only. It has no live RDP or Guacamole
> acceptance and does not prove that an installed runtime contains the feature.

`p110-control-v1` locates the repository's synthetic verification control.
`cloudflare-turnstile-v1` recognizes exactly one normalized `Verify you are
human` phrase, derives the fixed checkbox region immediately to its left, and
reports whether checkbox pixels are already visible or hover is required. The
`hcaptcha-checkbox-v1` profile separately requires one visible checkbox,
the human prompt, and nearby hCaptcha brand evidence. It rejects prompt-only
and hidden controls. The command accepts a registered `locatorId`, not raw
image bytes, a template
path, a display name, or provider routing. It captures a fresh frame through
the same service-bound authority as `desktop capture`, then returns the
matching `context`, `frameReceipt`, and an `observation`. `matched` means one
candidate was selected, `not_found` means no eligible candidate was found, and
`ambiguous` means the evidence did not support one safe selection. Only
`matched` has a non-null `selectedCandidateId`.

Text output reports `contextId`, `frameId`, `geometryEpoch`, `locatorId`, the
profile version, result status, selected candidate, and candidate count. It
never prints base64. JSON keeps the structured candidates and includes
`visualizationBase64` only when `--include-visualization` was requested. Frame
and visualization bytes remain response-only sensitive data.

HTTP and software-client requests use `action: "desktop_locate"`, top-level
`browserId`, `locator: { locatorId, maxCandidates }`, and
`includeVisualization`. Include `serviceName`, `agentName`, and `taskName` for
trace attribution; unauthenticated HTTP requests require all three. The
operation is observation-only. It does not click, move the pointer, type,
submit, authenticate, or solve a challenge. Generated client helpers are
`createServiceDesktopLocateRequest()`, `requestServiceDesktopLocate()`, and
`locateServiceDesktopControl()`.

### Desktop Evidence Episodes

Use the task-shaped observation action when the need is browser-external scene
evidence rather than a raw desktop frame:

```bash
agent-browser desktop evidence observe \
  --browser-id browser-123 \
  --episode-id stacking-check-1 \
  --service-name DesktopEvidence \
  --agent-name codex \
  --task-name inspect-stacking \
  --json
```

The `stacking_or_occlusion` evidence surface resolves presentation
capacity, route, display, process generation, window stacking, work area,
geometry, viewer, controller, and capture provider from service authority. It
does not accept caller displays, routes, window handles, coordinates, CDP
endpoints, or provider commands. It reserves and releases the exact active
presentation without parking a retained browser. If the scene is not already
capture-ready, the configured adapter fails closed instead of focusing or
rearranging the desktop.

Development runtimes also accept `evidenceSurface: "passkey_chooser"` with an
exact `serviceTabHandle` and exactly one selector-based `uiAction` click. Agent
Browser stages the isolated scene before the click, connects directly to the
same service-owned page target without activating it, records paired CDP
evidence that the chooser is absent from page content, captures the desktop,
then restores the prior geometry, stacking, maximize state, and focus. Raw DOM
and page screenshot bytes are discarded after a digest receipt is formed.
Production rejects this trigger before presentation or native mutation and
remains read-only pending Plan 0110.

HTTP and generic MCP requests use `action: "desktop_evidence_observe"`,
`browserId`, `episodeId`, either named `evidenceSurface`, optional
`includeFrame`, and all three attribution fields. `passkey_chooser` additionally
requires `serviceTabHandle` and `uiAction: { maxActions: 1, steps: [{ type:
"click", selector }] }`. MCP also exposes the dedicated
`desktop_evidence_observe` tool. Generated client helpers are
`createServiceDesktopEvidenceObserveRequest()`,
`requestServiceDesktopEvidenceObserve()`, and
`observeServiceDesktopEvidence()`. Frame bytes are returned only when
`includeFrame` is true and are removed from all durable projections.

### Synthetic Browser-External Prompt Observation

PoC 4 defines one read-only observation over a repository-owned fixture corpus:

```bash
agent-browser desktop prompt observe \
  --browser-id browser-123 \
  --prompt-profile-id p110-external-prompt-v1 \
  --service-name DesktopPerception \
  --agent-name fixture-agent \
  --task-name observe-fixture
```

| Option | Meaning |
| --- | --- |
| `--browser-id <id>` | Required retained service-owned browser identity |
| `--prompt-profile-id <id>` | Required fixed profile; only `p110-external-prompt-v1` is accepted |
| `--include-visualization` | Include a response-only synthetic visualization in JSON |
| `--service-name <name>` | Optional accountable service attribution for CLI requests |
| `--agent-name <name>` | Optional accountable agent attribution for CLI requests |
| `--task-name <name>` | Optional accountable task attribution for CLI requests |

The global `--session <name>` selects the daemon lane and is not included in
the request. Global `--session-name <name>` supplies the optional retained
browser session lane. `browserId` never selects a daemon. The CLI accepts no
pixels, page screenshot, DOM, prompt text, templates, thresholds, coordinates,
provider, route, display, URL, challenge kind, or input effect.

The response envelope contains `context`, `frameReceipt`, and
`promptObservation`, plus `visualizationBase64` only when requested.
`promptObservation` reports `detectionStatus`, `pageVisibility`,
`classification`, `handlingOutcome`, an optional `selectedCandidateId`, an
optional typed `operatorIntervention`, and a `blindnessReceipt`. The receipt's
`absent_from_fixture_page_inputs` claim is limited to independently produced
repository fixture page screenshot and DOM evidence. Text output allowlists
these typed axes and exact match counts; it omits pixels, raw DOM, prompt text,
hashes, and visualization bytes. A successful public observation allows only
`pageVisibility: "absent"` or `pageVisibility: "present"`.

> **Experimental:** PoC 4 is synthetic and source-only. It configures no
> production prompt provider. The public-ingress guarantee applies only after
> the corresponding ingress source is present in the build. That ingress
> resolves provider unavailability before dispatching this action and returns
> `desktop_prompt_provider_unavailable` before action-dispatch side effects.
> Fixture results and source presence do not prove installed behavior, live CDP
> blindness, or detection of a real browser prompt, extension popup, native
> dialog, credential manager, passkey prompt, CAPTCHA, or challenge.

HTTP requests use `action: "desktop_prompt_observe"` with top-level
`browserId`, `promptProfileId`, `includeVisualization`, optional `sessionName`,
and attribution. Unauthenticated HTTP requests require all three attribution
labels. MCP clients can use `service_request` or the dedicated
`desktop_prompt_observe` tool. Generated client helpers are
`createServiceDesktopPromptObserveRequest()`,
`requestServiceDesktopPromptObserve()`, and `observeServiceDesktopPrompt()`.

### Guarded Synthetic Desktop Interaction

P110 defines atomic observe, locate, act, and verify transactions over
repository-owned synthetic fixtures:

```bash
agent-browser desktop interact \
  --browser-id browser-123 \
  --controller-lease-id viewer-7 \
  --operation-id operation-7 \
  --recipe-id p110-foundation-stress-v1 \
  --service-name DesktopInteractor \
  --agent-name fixture-agent \
  --task-name stress-synthetic-control \
  --json
```

| Option | Meaning |
| --- | --- |
| `--browser-id <id>` | Required retained service-owned browser identity |
| `--controller-lease-id <id>` | Required current controller lease for the exact route and stream |
| `--operation-id <id>` | Required caller-generated opaque idempotency identity; it is distinct from transport request identity |
| `--recipe-id <id>` | Required registered recipe: `p110-pointer-keyboard-v1`, `p110-foundation-stress-v1`, `p131-controlled-x11-v1`, `cloudflare-turnstile-v1`, or `hcaptcha-checkbox-v1` |
| `--service-name <name>` | Required accountable service label |
| `--agent-name <name>` | Required accountable agent label |
| `--task-name <name>` | Required accountable task label |

> **Experimental:** `p131-controlled-x11-v1` is available only from an exact
> installed development or production generation whose immutable manifest
> enables the controlled X11/XTEST provider and whose binary matches the
> manifest digest. Unmanifested binaries and unknown runtime environments fail
> before capture, controller mutation, or input. This is not a general desktop
> control capability.

The pointer-keyboard recipe derives its target from a fresh `p110-control-v1` observation. It
owns the deterministic pointer arc, one left click, fixed non-sensitive test
text, cleanup, and after-state verifier. Callers cannot supply coordinates,
motion paths, timing, buttons, arbitrary keys or text, clipboard content,
provider routing, focus actions, or controller takeover.

The foundation-stress recipe runs the same source engine across deterministic
success, replay, conflict, cleanup, verification, prompt-intervention, and
handoff scenarios without adding a production provider.

The controlled X11 recipe uses the repository-owned, network-free fixture in
`scripts/fixtures/controlled-x11-provider.py`. It derives the display, route,
target, fixed benign text, and provider generation internally. Caller supplied
coordinates, display names, paths, executables, provider URLs, and arbitrary
input remain forbidden.

The `cloudflare-turnstile-v1` recipe uses a fresh bound frame and bounded
Tesseract TSV evidence to locate one exact phrase. It derives the checkbox
region, follows a deterministic curved pointer path through the fixed xdotool
adapter, then recaptures the desktop. Button-down is refused unless hover has
revealed checkbox geometry at the same bound region. One click is followed by
fresh after-state verification and is never retried automatically.

The `hcaptcha-checkbox-v1` recipe uses its separate prompt, brand, geometry,
and visible-control proof. It emits the same bounded pointer motion and at most
one click with no keyboard events. A post-click `challenge_open` or
`inconclusive` result is terminal and never starts image, audio, or
accessibility challenge solving.

The request requires an existing controller lease; `desktop interact` never
requests, renews, releases, or takes over control. The complete transaction is
proven only with an injected in-memory synthetic fixture provider. It is not a
Turnstile, CAPTCHA, passkey, LastPass, credential, or general desktop-control
workflow except for the narrowly registered Turnstile and hCaptcha checkbox
recipes, and source presence is not installed or live proof.

HTTP and software clients use `action: "desktop_interact"`, top-level
`browserId`, `controllerLeaseId`, `operationId`, and either registered
`recipe.recipeId`. All three attribution
labels, `serviceName`, `agentName`, and `taskName`, are required. MCP clients
can use `service_request` or the dedicated `desktop_interact` tool. Generated
client helpers are `createServiceDesktopInteractRequest()`,
`requestServiceDesktopInteract()`, and `runServiceDesktopInteraction()`.

Use `action: "challenge_control_evaluate"` for a no-launch, provider-free
challenge lifecycle receipt. Supply `challengeProfileId` as either
`turnstile-checkbox-p169-v1` or `hcaptcha-checkbox-p181-v2`, plus one
`scenarioOutcome`: `not_present`, `eligible`, `passed`, `denied`, or
`intervention_required`. The request accepts no pixels, coordinates, detector
settings, provider controls, or retry options. Its composite receipt always
reports `evidenceClass: "provider_free_scenario"` and
`emittedEffects: false`; it is contract evidence, not live CAPTCHA acceptance.

Use `service_challenge_task_start`, `service_challenge_task_status`,
`service_challenge_task_resume`, and `service_challenge_task_cancel` when one
durable Service task must own the provider-free challenge sequence. Start binds
a registered challenge profile, fixture scenario, site-policy digest,
downstream intent, caller principal, and exact current `serviceTabHandle`.
Resume executes the registered fixture once under a unique `operationId` and
returns one receipt that separates delivery, verification, challenge outcome,
cooldown, intervention, and downstream admission. Replaying the same operation
returns the persisted terminal receipt. These W5 actions never launch a
browser, emit input, contact a provider, use credentials, or prove live CAPTCHA
acceptance.

Challenge-aware Authentication Run start accepts `challengeTaskId` and
`sitePolicyId` only as a pair. Challenge-aware `navigate` additionally requires
the authenticated `clientSubjectId`, or `callerId` on the direct native path, a
unique `operationId`, and the exact current `serviceTabHandle`. The Service
resolves and hashes the effective site policy,
then verifies the principal, downstream intent, and tab before confirmation,
recovery, browser launch, or dispatch. Successful admission and any later
consumer failure expose the typed `challengeConsumerAdmission` receipt; a later
failure does not rewrite the retained challenge outcome or admission decision.
This consumer gate grants no CAPTCHA, provider, credential, retry, or production
authority.

Receipts contain authority, hashed input, cleanup, and verification metadata.
They do not contain frame pixels, plaintext typed content, or the full motion
path. A partial input effect returns an explicit uncertain receipt and is never
automatically retried.

The foundation-stress receipt projects operation presence, replay, cleanup,
verification, and only an existing opaque handoff ID and state. Each individual
receipt keeps `entryGate: "closed_live_evidence_required"`; it never opens
planning by itself. Text and dashboard summaries never expose operation IDs,
operation digests, handoff URLs, raw routes, provider URLs, text, pixels, or
paths. Only a separate aggregate source-acceptance record may state
`planning_open_implementation_blocked` after the complete source corpus passes.
That aggregate state opens discrete planning only. Implementation and live
capability remain blocked pending separately authorized installed-provider
proof.

### Get Info

```bash
agent-browser get text <sel>          # Get text content
agent-browser get html <sel>          # Get innerHTML
agent-browser get value <sel>         # Get input value
agent-browser get attr <sel> <attr>   # Get attribute
agent-browser get title               # Get page title
agent-browser get url                 # Get current URL
agent-browser get cdp-url             # Get CDP WebSocket URL (for DevTools, debugging)
agent-browser get count <sel>         # Count matching elements
agent-browser get box <sel>           # Get bounding box
agent-browser get styles <sel>        # Get computed styles
```

### Check State

```bash
agent-browser is visible <sel>        # Check if visible
agent-browser is enabled <sel>        # Check if enabled
agent-browser is checked <sel>        # Check if checked
```

### Find Elements (Semantic Locators)

```bash
agent-browser find role <role> <action> [value]       # By ARIA role
agent-browser find text <text> <action>               # By text content
agent-browser find label <label> <action> [value]     # By label
agent-browser find placeholder <ph> <action> [value]  # By placeholder
agent-browser find alt <text> <action>                # By alt text
agent-browser find title <text> <action>              # By title attr
agent-browser find testid <id> <action> [value]       # By data-testid
agent-browser find first <sel> <action> [value]       # First match
agent-browser find last <sel> <action> [value]        # Last match
agent-browser find nth <n> <sel> <action> [value]     # Nth match
```

**Actions:** `click`, `fill`, `type`, `hover`, `focus`, `check`, `uncheck`, `text`

**Options:** `--name <name>` (filter role by accessible name), `--exact` (require exact text match)

Role locators use Chrome's accessibility tree, matching the browser-computed
role and accessible name used by snapshots. This covers names from
`aria-labelledby`, hidden referenced text, implicit roles, dynamically mounted
elements, and supported iframe or shadow-tree targets. Exact matching never
falls back to raw `textContent`, and temporary locator refs are removed after
both successful and failed actions.

**Examples:**

```bash
agent-browser find role button click --name "Submit"
agent-browser find text "Sign In" click
agent-browser find label "Email" fill "test@test.com"
agent-browser find first ".item" click
agent-browser find nth 2 "a" text
```

### Wait

```bash
agent-browser wait <selector>         # Wait for element to be visible
agent-browser wait <ms>               # Wait for time (milliseconds)
agent-browser wait --text "Welcome"   # Wait for text to appear (substring match)
agent-browser wait --url "**/dash"    # Wait for URL pattern
agent-browser wait --load networkidle # Wait for load state
agent-browser wait --fn "window.ready === true"  # Wait for JS condition

# Wait for text/element to disappear
agent-browser wait --fn "!document.body.innerText.includes('Loading...')"
agent-browser wait "#spinner" --state hidden
```

**Load states:** `load`, `domcontentloaded`, `networkidle`

### Batch Execution

Execute multiple commands in a single invocation. Commands can be passed as
quoted arguments or piped as JSON via stdin. This avoids per-command process
startup overhead when running multi-step workflows.

```bash
# Argument mode: each quoted argument is a full command
agent-browser batch "open https://example.com" "snapshot -i" "screenshot"

# With --bail to stop on first error
agent-browser batch --bail "open https://example.com" "click @e1" "screenshot"

# One daemon queue lease with target identity checks and structured timings
agent-browser batch --dependent --bail "click @e1" "wait 1000" "screenshot"

# Stdin mode: pipe commands as JSON
echo '[
  ["open", "https://example.com"],
  ["snapshot", "-i"],
  ["click", "@e1"],
  ["screenshot", "result.png"]
]' | agent-browser batch --json
```

`--dependent` parses every step before execution, submits one daemon-owned job,
and returns ordered step results with queue, preparation, action, serialization,
and total timings. Target-stable steps fail if active target identity changes.
Navigation and tab commands explicitly rebind the following step. Nested
batches and daemon lifecycle actions such as `launch`, `close`, and CDP attach
or detach are rejected in this mode. The existing batch behavior is unchanged
when `--dependent` is absent.

### Clipboard

```bash
agent-browser clipboard read                      # Read text from clipboard
agent-browser clipboard write "Hello, World!"     # Write text to clipboard
agent-browser clipboard copy                      # Copy current selection (Ctrl+C)
agent-browser clipboard paste                     # Paste from clipboard (Ctrl+V)
```

Clipboard reads use a three-second renderer deadline plus a short CDP response
grace period. An empty clipboard succeeds with `text: ""`, `empty: true`, and
`clipboardOutcome: "success_empty"` in JSON output. Failures include a
`diagnostic` JSON suffix with a stable `code`, target `recovery` result, and
`recommendedAction`. If recovery is `replace_tab_required`, replace only the
affected tab before retrying the read.

Use `agent-browser click <selector> --capture-clipboard-write --json` only when
the click is expected to call `Clipboard.writeText`. The opt-in response reports
whether that method was invoked and returns its last text argument, capped at
4096 characters with truncation metadata. The original method descriptor is
restored before the command completes, including when the click fails. This
does not capture `Clipboard.write`, legacy `execCommand`, or native browser UI.

### Mouse Control

```bash
agent-browser mouse move <x> <y>      # Move mouse
agent-browser mouse down [button]     # Press button (left/right/middle)
agent-browser mouse up [button]       # Release button
agent-browser mouse wheel <dy> [dx]   # Scroll wheel
```

### Browser Settings

```bash
agent-browser set viewport <w> <h> [scale]  # Set viewport size (scale for retina, e.g. 2)
agent-browser set device <name>       # Emulate device ("iPhone 14")
agent-browser set geo <lat> <lng>     # Set geolocation
agent-browser set offline [on|off]    # Toggle offline mode
agent-browser set headers <json>      # Extra HTTP headers
agent-browser set credentials <u> <p> # HTTP basic auth
agent-browser set media [dark|light]  # Emulate color scheme
```

### Cookies & Storage

```bash
agent-browser cookies                 # Get all cookies
agent-browser cookies set <name> <val> # Set cookie
agent-browser cookies clear           # Clear cookies

agent-browser storage local           # Get all localStorage
agent-browser storage local <key>     # Get specific key
agent-browser storage local set <k> <v>  # Set value
agent-browser storage local clear     # Clear all

agent-browser storage session         # Same for sessionStorage
```

### Network

```bash
agent-browser network route <url>              # Intercept requests
agent-browser network route <url> --abort      # Block requests
agent-browser network route <url> --body <json>  # Mock response
agent-browser network unroute [url]            # Remove routes
agent-browser network requests                 # View tracked requests
agent-browser network requests --filter api    # Filter requests
agent-browser network requests --type xhr,fetch  # Filter by resource type
agent-browser network requests --method POST   # Filter by HTTP method
agent-browser network requests --status 2xx    # Filter by status (200, 2xx, 400-499)
agent-browser network request <requestId>      # View full request/response detail
agent-browser network har start                # Start HAR recording
agent-browser network har stop [output.har]    # Stop and save HAR (temp path if omitted)
```

### Tabs & Windows

For an owner-managed session, creating a tab after an owner restart reconnects to its verified live browser and preserves existing tabs.

```bash
agent-browser tab                     # List tabs
agent-browser tab new [url]           # New tab (optionally with URL)
agent-browser tab <n>                 # Switch to tab n
agent-browser tab close [n]           # Close tab
agent-browser window new              # New window
agent-browser window new <url> --same-profile  # New window in the current profile
```

### Frames

```bash
agent-browser frame <sel>             # Switch to iframe
agent-browser frame main              # Back to main frame
```

### Dialogs

```bash
agent-browser dialog accept [text]    # Accept (with optional prompt text)
agent-browser dialog dismiss          # Dismiss
agent-browser dialog status           # Check if a dialog is currently open
```

By default, `alert` and `beforeunload` dialogs are automatically accepted so they never block the agent. `confirm` and `prompt` dialogs still require explicit handling. Use `--no-auto-dialog` (or `AGENT_BROWSER_NO_AUTO_DIALOG=1`) to disable automatic handling.

When a JavaScript dialog is pending, all command responses include a `warning` field with the dialog type and message.

For Service requests, keep the original authorized `serviceTabHandle` when checking
or resolving a dialog. On the already active target, `dialog` avoids page metadata
reads that a pending modal can block. Resolve the dialog before requesting another
snapshot; a timeout alone does not justify replacing the tab or changing identity.

### Diff

```bash
agent-browser diff snapshot                              # Compare current vs last snapshot
agent-browser diff snapshot --baseline before.txt        # Compare current vs saved snapshot file
agent-browser diff snapshot --selector "#main" --compact # Scoped snapshot diff
agent-browser diff screenshot --baseline before.png      # Visual pixel diff against baseline
agent-browser diff screenshot --baseline b.png -o d.png  # Save diff image to custom path
agent-browser diff screenshot --baseline b.png -t 0.2    # Adjust color threshold (0-1)
agent-browser diff url https://v1.com https://v2.com     # Compare two URLs (snapshot diff)
agent-browser diff url https://v1.com https://v2.com --screenshot  # Also visual diff
agent-browser diff url https://v1.com https://v2.com --wait-until networkidle  # Custom wait strategy
agent-browser diff url https://v1.com https://v2.com --selector "#main"  # Scope to element
```

### Debug

```bash
agent-browser trace start [path]      # Start recording trace
agent-browser trace stop [path]       # Stop and save trace
agent-browser profiler start          # Start Chrome DevTools profiling
agent-browser profiler stop [path]    # Stop and save profile (.json)
agent-browser console                 # View console messages (log, error, warn, info)
agent-browser console --json          # JSON output with raw CDP args for programmatic access
agent-browser console --clear         # Clear console
agent-browser errors                  # View page errors (uncaught JavaScript exceptions)
agent-browser errors --clear          # Clear errors
agent-browser highlight <sel>         # Highlight element
agent-browser inspect                 # Open Chrome DevTools for the active page
agent-browser state save <path>       # Save auth state
agent-browser state load <path>       # Load auth state
agent-browser state list              # List saved state files
agent-browser state show <file>       # Show state summary
agent-browser state rename <old> <new> # Rename state file
agent-browser state clear [name]      # Clear states for session
agent-browser state clear --all       # Clear all saved states
agent-browser state clean --older-than <days>  # Delete old states
```

### Navigation

```bash
agent-browser back                    # Go back
agent-browser forward                 # Go forward
agent-browser reload                  # Reload page
```

### Setup

```bash
agent-browser install                 # Check for installed Stock Chrome or configured Chromium StealthCDP
agent-browser install chromiumQ  # Download the preferred patched Chromium release when available
agent-browser install doctor          # Check binary drift, launch readiness, and remote-view privilege state
agent-browser doctor windows-browser  # Diagnose WSL to Windows browser CDP routing
agent-browser doctor windows-browser --scan-ports --firewall  # Scan bounded ports and query Windows firewall state
agent-browser doctor remote-view      # Diagnose Guacamole, XRDP, RDP users, privileges, displays, and display access
agent-browser doctor remote-view --session <name> --route-id <id> --json  # Separate requested-route readiness from global advisories
agent-browser setup windows-browser --print-powershell  # Print reviewed Windows routing setup script
agent-browser setup windows-browser --print-powershell --doctor  # Embed current route diagnostics in the script
agent-browser install --with-deps     # Also install system deps (Linux)
agent-browser install --with-deps --with-remote-view-privileges  # Install Linux RDP/Guacamole privilege helper
agent-browser upgrade                 # Upgrade agent-browser to the latest version
```

## Authentication

The public Auth helper exposes `inspectLoginProgress({loginId})` or `inspectLoginProgress({requestId})` for read-only, evidence-backed progress. `summarizeLoginProgress` projects an existing public observation without effects. Selection, request submission, confirmed actionable delivery, expiry, denial and unknown input remain distinct; a review state or URL alone never means the operator received a request. Native operator ownership is metadata, not proof of human activity. Follow the returned read-only next operation; the summary grants no credential or Native input authority.

agent-browser provides multiple ways to persist login sessions so you don't re-authenticate every run.

### Quick summary

| Approach | Best for | Flag / Env |
|----------|----------|------------|
| **Default runtime profile** | Stable browser state in `~/.agent-browser/runtime-profiles/default/user-data` across runs | Automatic |
| **Named runtime profile** | Isolated persistent browser state for a specific account or workflow | `--runtime-profile <name>` / `AGENT_BROWSER_RUNTIME_PROFILE` |
| **Persistent profile** | Full browser state in a custom directory across restarts | `--profile <path>` / `AGENT_BROWSER_PROFILE` |
| **Session persistence** | Auto-save/restore cookies + localStorage by name | `--session-name <name>` / `AGENT_BROWSER_SESSION_NAME` |
| **Import from your browser** | Grab auth from a Chrome session you already logged into | `--auto-connect` + `state save` |
| **State file** | Load a previously saved state JSON on launch | `--state <path>` / `AGENT_BROWSER_STATE` |
| **Auth vault** | Store credentials locally (encrypted), login by name | `auth save` / `auth login` |

When a Remote View provider is configured, ordinary `open` and `remote-view open` both register a new explicit `--runtime-profile <name>` plus `--profile <absolute-directory>` binding. Create the directory first. Reusing the name with another directory, or the directory with another name, fails before browser allocation. A symlink and its target identify the same physical directory. Keep the original profile ID. Linux skips version probes for Windows `.exe` files, so their version may be unavailable.

## Import auth from your browser

If you are already logged in to a site in Chrome, you can grab that auth state and reuse it:

```bash
# 1. Launch Chrome with remote debugging enabled
#    macOS:
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --remote-debugging-port=9222
#    Or use --auto-connect to discover an already-running Chrome

# 2. Connect and save the authenticated state
agent-browser --auto-connect state save ./my-auth.json

# 3. Use the saved auth in future sessions
agent-browser --state ./my-auth.json open https://app.example.com/dashboard

# 4. Or use --session-name for automatic persistence
agent-browser --session-name myapp state load ./my-auth.json
# From now on, --session-name myapp auto-saves/restores this state
```

> **Security notes:**
> - `--remote-debugging-port` exposes full browser control on localhost. Any local process can connect. Only use on trusted machines and close Chrome when done.
> - State files contain session tokens in plaintext. Add them to `.gitignore` and delete when no longer needed. For encryption at rest, set `AGENT_BROWSER_ENCRYPTION_KEY` (see [State Encryption](#state-encryption)).

For full details on login flows, OAuth, 2FA, cookie-based auth, and the auth vault, see the [Authentication](docs/src/app/sessions/page.mdx) docs.

### Deterministic service authentication

Service clients can use `service_authentication_recipe_status`, then
`service_authentication_run_start`, `status`, `resume`, and `cancel` to restore
a short-lived site session in an exact retained service tab. Runs are bound to
the original profile, browser, session, tab, organization, vault account, and
versioned site recipe. Browser effects are recorded before execution; a crash
returns an unknown-effect error instead of replaying a credential or OTP
submission.

The `bill-login-v1` recipe supports BILL identifier, password, and SMS OTP
forms. When its exact signed-out Spend deep link renders BILL's `Page Not
Found`, the owning Authentication Run enters the recipe's fixed login URL
before classifying the page. Other unsupported pages remain operator
intervention and are never redirected. Set `IM_RECEIPTS_LOCAL_API_BASE_URL` to an HTTP loopback IM Receipts API
and `IM_RECEIPTS_SEALED_AUTH_CAPABILITY` to its matching capability of at least
32 characters. The watch is armed before password submission can trigger SMS.
The OTP crosses only the protected loopback response and is absent from MCP,
CLI, durable run state, and public status projections.

## Sessions

Run multiple isolated browser instances.

Native browser commands without attribution use `serviceName=agent-browser-cli`
and the session name as `agentName`. This gives successive CLI connections a
stable self-declared identity. A first `open` checks `profile_use` and `tab_create`
before creating its tab; retained browsers continue to require current tab
custody. Session labels do not grant access to restricted profiles.
Owned-tab binding preserves native `eval` arguments and its per-command deadline.
Explicit Service API evaluation still requires `timeoutMs` and `maxReturnBytes`.

```bash
# Different sessions
agent-browser --session agent1 open site-a.com
agent-browser --session agent2 open site-b.com

# Or via environment variable
AGENT_BROWSER_SESSION=agent1 agent-browser click "#btn"

# List active sessions
agent-browser session list
# Output:
# Active sessions:
# -> default
#    agent1

# Show current session
agent-browser session
```

The guarded runtime-host foundation can route several named sessions through
one authenticated daemon process while keeping each session in an independent
serialized lane. Set `AGENT_BROWSER_RUNTIME_HOST=1` for disposable validation.
Closing one lane leaves the other lanes running. Workstation installation
selects this shared host for ordinary CLI sessions. A current binary can still
connect to an existing legacy per-session daemon for an explicit handoff, but
it will not create a new legacy daemon. If no runtime host is selected, run
`agent-browser install workstation --apply --json` before launching a lane.

The legacy `--force-browserless-upgrade` flag remains accepted for compatibility.
It records the operator's choice; live work and uncertain observations remain
advisory. Optional `install workstation live --json` reports what Agent Browser
currently thinks is live without requiring acknowledgment or blocking an upgrade.

The operator can explicitly choose `--runtime-replacement-policy full-shutdown`
to end owned runtime sessions while preserving profile directories and credentials.
A dry-run reports targets; `--expected-runtime-replacement-plan-digest` optionally
pins those targets. Exact process identities remain checked before effects.

On Linux, named sessions can run as lanes under one bounded user-scoped runtime
host service without launching a browser. Each install records the exact
executable and fixed loopback stream port in a lane manifest. Status reports
shared-host executable drift, port conflicts, restart exhaustion, and whether
the lane stream is reachable.
Supervisor startup recreates a missing socket directory after reboot with
private permissions before writing its authentication token.
The Linux runtime host mounts private, mode-0700 state directories at `/tmp` and
`/var/tmp`. Their backing storage survives host retirement so retained browsers
can still create temporary files. It is scoped by the systemd unit name under
the user state directory. Never remove that storage while a retained browser
references it. Replacing the unit does not repair a browser already holding a
deleted temporary directory; that requires a separate ownership-preserving
recovery.

After an accepted workstation convergence, repeating `supervisor install` for
the same lane and port may rebind its stale manifest to the exact selected
generation. A clean candidate rollback may do the same only when that selected
generation still owns the authenticated ingress presentation receipt. Other
pre-acceptance executable drift fails closed.
During a hot upgrade, exact old-generation supervisor drift is transitional
only while one candidate runtime host owns convergence. Acceptance stops the
old supervisor unit, rewrites its lane manifests to the selected generation,
and leaves the unit enabled without launching a second host.
The runtime-host unit uses `KillMode=process` so retiring the host does not
signal retained browser or display descendants. Browser and route cleanup remain
separate operations requiring their ownership checks.

```bash
# Install one named lane and start or reuse the shared runtime host
agent-browser session supervisor install messages-v4 --stream-port 39716

# Inspect the exact unit, executable, restart, and port state
agent-browser session supervisor status messages-v4 --json

# Plan a browserless transfer of the selected host into systemd custody
agent-browser session supervisor recover-host --dry-run --json

# Apply only the exact plan returned by dry-run
agent-browser session supervisor recover-host --apply \
  --expected-plan-digest <sha256> --json

# Close and remove only this lane
agent-browser session supervisor remove messages-v4
```

`recover-host` is host-scoped and never launches or closes a browser. It
checks the selected host, exact process identity, ports, supervisor manifests
and current boot. Live-work observations are advisory; the operator decides
whether to proceed. If an effect becomes uncertain, inspect the durable transaction and
resume it once with its exact transaction ID and revision; do not repeat
`--apply`:

```bash
agent-browser session supervisor recover-host --resume \
  --transaction-id <id> --expected-revision <revision> --json
```

The remove operation preserves browser profiles, browser storage, service
state, other lanes, and unrelated user services. It stops the shared host only
after the final supervised lane is removed. The host does not open a browser
until an authenticated effectful request explicitly asks it to.
Legacy `agent-browser-session@<name>.service` starts are retained as oneshot
forwarders that admit the named lane into the shared host; they cannot launch a
per-session daemon.

Each session has its own:

- Browser instance
- Cookies and storage
- Navigation history
- Authentication state

## Configured Runtime Profiles

The config file can now define managed runtime profiles directly. This is the
foundational model for agent-browser to become an agent-facing browser tool with
stable per-profile defaults and service-specific login hints.

```json
{
  "defaultRuntimeProfile": "work",
  "runtimeProfiles": {
    "work": {
      "userDataDir": "~/.agent-browser/runtime-profiles/work/user-data",
      "browserFamily": "chrome",
      "launch": {
        "headed": true,
        "leaveOpen": true,
        "proxy": "http://proxy.internal:8080"
      },
      "auth": {
        "sessionName": "work-session",
        "manualLoginPreferred": true
      },
      "services": {
        "google": {
          "manualLoginPreferred": true
        }
      },
      "preferences": {
        "defaultViewport": "960x640"
      }
    }
  },
  "service": {
    "profiles": {
      "work": {
        "name": "Work",
        "allocation": "per_service",
        "keyring": "basic_password_store",
        "targetServiceIds": ["google", "acs"],
        "authenticatedServiceIds": ["google"],
        "sharedServiceIds": ["JournalDownloader"],
        "manualLoginPreferred": true
      }
    },
    "sessions": {
      "journal-session": {
        "serviceName": "JournalDownloader",
        "agentName": "article-probe-agent",
        "taskName": "probeACSwebsite",
        "profileId": "work",
        "lease": "exclusive",
        "cleanup": "close_tabs"
      }
    }
  }
}
```

Today, agent-browser applies the selected runtime profile's `userDataDir`,
browser family, launch settings, auth session name, and service login hints. A service with
`manualLoginPreferred` emits an advisory warning when navigation targets known
login hosts for that service, so agents can switch to detached `runtime login`.
Use the attachable manual-login flow only for sites where DevTools during login
is accepted. Set `launch.leaveOpen` or pass `--leave-open` when you want
`close` to preserve the managed browser and its task for continuation. The
leave-open preference survives host restart and protects the retained task from
idle cleanup. Use `--leave-open false close` to end that task explicitly;
peer tasks keep their browser. After a graceful runtime-host stop, the next
command on the same session and profile reattaches its retained browser.
Ordinary browser actions ignore legacy upgrade markers; operator warnings stay advisory.

Use the owning upgrade transaction's status and recovery commands before retrying;
do not remove the drain marker to bypass it.
Set `preferences.defaultViewport` to a `WIDTHxHEIGHT` value, such as
`960x640`, when a runtime profile should resize the browser content area after
launch and before the requested command runs.

Set `runtimeProfiles.<name>.browserFamily` to `chrome`, `chromium`, `brave`,
`edge`, or `unknown` to bind a managed profile to the browser family that
created it. agent-browser refuses a different resolved browser family by
default because Chrome and Chromium profile directories are not safe to
mix-and-match. Start with a blank profile for a new browser family. Operators
can force an intentional mismatch by setting
`AGENT_BROWSER_ALLOW_PROFILE_BROWSER_MISMATCH=true`.

The `service.profiles` and `service.sessions` maps define service control-plane
metadata for profile allocation, keyring posture, caller ownership, profile
binding, lease state, and cleanup policy. These records are exposed through
service status, MCP resources, and the HTTP service APIs. An existing managed
session inherits the profile proven by its exact current runtime owner before
any generic default. A request route hint cannot override the daemon's exact
current route. A conflicting explicit profile is rejected, and retained session or browser records without current ownership
proof remain available for inspection instead of being reassigned. Explicit
`--runtime-profile` and `--profile` values select identity for genuinely new,
unbound sessions. When a new launch command omits both, `serviceName` plus
`targetServiceId`, `targetService`, `targetServiceIds`,
`targetServices`, `siteId`, `siteIds`, `loginId`, or `loginIds` lets
agent-browser choose a persisted service profile. The
selector first prefers `authenticatedServiceIds` matches, then
`targetServiceIds` matches, then the caller `sharedServiceIds` match. Launches
that select a runtime profile or custom profile path now bind the active browser
record to a service profile. Session records expose `profileSelectionReason`
as `existing_owner`, `authenticated_target`, `account_match`, `target_match`,
`service_allow_list`, `browser_build_default`, or `explicit_profile`, and launch events mirror that value in
`details.profileSelectionReason`. They also expose `profileLeaseDisposition`
as `new_browser`, `reused_browser`, or `active_lease_conflict` plus
`profileLeaseConflictSessionIds` when another exclusive session already holds
the same profile. Service-scoped launches reject active exclusive profile
conflicts by default before browser start; set `profileLeasePolicy: "wait"` and
`profileLeaseWaitTimeoutMs` to keep the job queued while polling for release,
leaving the worker available for other commands. Same-session retained browser
reuse remains allowed. MCP typed browser tools accept the same target profile hints,
so clients can use `browser_navigate` or other typed tools
without falling back to `browser_command`.
Run `pnpm test:service-profile-target-mcp-live` to validate the live typed MCP
target-hint profile selection path.
Run `pnpm test:service-request-live` to validate that HTTP
`/api/service/request` and MCP `service_request` queue intent-based browser
actions with profile hints and retained job metadata. Copied access-plan
requests include the planner-selected `runtimeProfile`, profile path when one
is configured, and `browserBuild`, so a dashboard launch uses the intended
browser/profile lane instead of falling back to the default runtime profile.
Run `pnpm test:service-profile-lease-wait-live` during manual full-CI or
release-gating checks that touch profile selection, profile lease waiting,
service request, trace summary, dashboard trace, or service observability
client behavior. It intentionally stays out of ordinary CI.
The background reaper records its latest pass in the private
`~/.agent-browser/service/browser-session-reaper.json`, including timestamps,
cleanup counts and bounded failure/deferral codes even when stderr is discarded.
A running or stale receipt does not prove successful maintenance. Historical
idle-closed peers do not veto current retirement; older allocation peers require
positive original-process exit evidence before exclusion. Legacy orphan tab
records are reconciled to closed while preserving history. TTL defaults and
live/uncertain peer protection remain unchanged.

Run `pnpm test:service-status-no-launch` to validate that service status remains
read-only when launch defaults such as `AGENT_BROWSER_ARGS` are configured.
Run `pnpm test:service-remedies-cli-no-launch` to validate that the CLI remedy
ladder renders affected browser IDs and batch apply commands from persisted
incidents without launching Chrome.
Run `pnpm test:service-remedies-json-no-launch` to validate that the JSON
remedy ladder keeps the same affected browser IDs, incident IDs, and batch
apply commands without launching Chrome.
Run `pnpm test:service-remedies-apply-json-no-launch` to validate that
`service remedies apply --escalation monitor_attention`,
`--escalation browser_degraded`, and `--escalation os_degraded_possible` return
apply responses and update persisted monitor or browser state without launching
Chrome.
Run `pnpm test:service-contracts-no-launch` to validate that HTTP
`/api/service/contracts` returns compatibility metadata without launching or
recording a browser, and that `getServiceContracts()` exposes the profile
lookup/readiness client-helper metadata to software clients.
Run `pnpm test:service-profile-lookup-no-launch` to validate that HTTP
`/api/service/profiles/lookup` selects an authenticated target profile over a
target-only profile from seeded temporary service state without launching a
browser and reports the matched profile field and identity. The same smoke
calls `lookupServiceProfile()` against the live stream server so the
software-client helper is covered end to end.
Run `pnpm test:service-profile-sources-no-launch` to validate that profile
collections, profile lookup, and access-plan responses report config and
persisted-state profile provenance across HTTP, MCP, and the service client
without launching a browser.
Run `pnpm test:mcp-read-no-launch` to validate that MCP resource reads remain
read-only under the same launch defaults.
Path-selected pull-request CI runs the draft browser capability registry sample
guard when the Service Client surface is selected. Selected Rust changes run
affected provider-free compartments. When those changes touch service-owned
Rust surfaces, the same job follows with the no-launch service contract
metadata, profile-source, site-policy source, and HTTP and MCP incident-summary
smokes, covering
the future browser registry fixture, service contract metadata, effective
profile and site-policy provenance, and grouped service incident remedies
without starting Chrome. Service request action changes must keep `SERVICE_REQUEST_ACTIONS`,
`docs/dev/contracts/service-request.v1.schema.json`, MCP `service_request`,
HTTP `/api/service/request`, and generated `@agent-browser/client` helpers
aligned; the selected parity, client, and service-Rust gates include no-launch guards for
that invariant. Run both incident-summary smokes before changing incident
summary grouping or filters; together they guard HTTP `summary=true` and MCP
`service_incidents` with `summary: true` across state, severity, escalation,
handling-state, browser, profile, session, service, agent, task, and since
filters.
Use `POST /api/service/browser-capability-registry/<collection>/<id>`, MCP
`service_browser_capability_registry_upsert`, or
`upsertServiceBrowserCapabilityRegistryRecord()` to add or replace one advisory
browser registry record through the service worker queue. The path collection
and ID are authoritative, and the upsert response keeps `routingApplied: false`
until the registry becomes routing policy.
Run `pnpm test:service-shutdown-faulted-live` to validate that a force-kill
failure leaves the persisted service browser record `faulted` and escalates the
incident as possible OS degradation.
When commands include `serviceName`, `agentName`, or `taskName`, the active
session record also captures that caller context for traceability. Profile
selection should prefer a profile with credentials and usable auth state for
the target site or identity provider, not merely the profile owned by the
calling service. Use `targetServiceIds` to record intended target services such
as `google`, `microsoft`, or `acs`, and `authenticatedServiceIds` for target
services currently believed to have usable login state. Request payloads can
use `siteId` or `loginId` as caller-facing aliases when that matches the
operator's vocabulary better than target service. Config mutations
enforce profile/session ownership policy: `caller_supplied` profiles must
include `userDataDir`, `per_service` profiles may list at most one
`sharedServiceIds` entry, session `profileId` must reference a persisted
profile, and omitted session `owner` values are inferred from `agentName` or
`serviceName`.

Software clients should normally request the login identity they need and let
agent-browser choose the matching profile. Register the profile with its target
identity and the service allowed to use it:

```ts
await registerServiceLoginProfile({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  id: 'journal-acs',
  serviceName: 'JournalDownloader',
  loginId: 'acs',
});
```

When migrating an existing browser profile into agent-browser ownership, use
`registerExternalProfile()` instead of relying on a default profile fallback.
The registration records `profileOrigin: "external_byop"`, the caller service,
target identity, account ids, user-data directory, and browser compatibility
evidence so access plans and cleanup can treat it differently from an
agent-browser-created profile:

```ts
await registerExternalProfile({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  id: 'auracall-chatgpt',
  serviceName: 'AuraCall',
  agentName: 'auracall-api',
  loginId: 'chatgpt',
  accountId: 'consult@example.com',
  userDataDir: '/home/me/.auracall/browser-profiles/chatgpt',
  browserBuild: 'chromiumQ',
  browserFamily: 'chromium',
  compatibilityEvidence: 'validated_with_existing_provider_profile',
});
```

External profile origins are explicit: `external_byop` is registered for
service lease policy but kept conservative for cleanup, while
`external_observed` is process/resource evidence only and is never treated as
owned profile data.

When that registered BYOP profile already has a running Chrome with an explicit
DevTools endpoint, adopt the lane instead of launching a duplicate browser:

```ts
await requestServiceExternalByopAdopt({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceName: 'AuraCall',
  agentName: 'auracall-api',
  taskName: 'reuseExistingChatgptChrome',
  runtimeProfile: 'auracall-chatgpt',
  cdpUrl: 'ws://127.0.0.1:9222/devtools/browser/<id>',
  url: 'https://chatgpt.com/',
});
```

The `external_byop_adopt` service request action requires a registered
`external_byop` profile and exactly one of `cdpUrl` or `cdpPort`. It records the
browser as `host: "attached_existing"`, returns a lease-backed
`serviceTabHandle`, and leaves cleanup as detach so agent-browser does not close
the caller-owned browser by default. The next access plan for the same identity
can then return `reuse_existing_browser` with `browserId` and `sessionName`
route hints. `external_observed` profiles are still process evidence only and
are not reusable identity lanes.

MCP `service_request` routes a handle-only browser operation using the returned
`serviceTabHandle.sessionName` or its session-prefixed `browserId`. Keep the
original handle; there is no need to duplicate its route fields. Explicit route
selectors remain subject to conflict and ownership checks.

MCP daemon-backed tool results preserve the daemon's `id`, `failure`, and
`terminalOutcome` when present. Use `terminalOutcome.provenance.requestId` and
`jobId` to correlate an ownership refusal with Service records; inspect the
structured failure recourse before retrying. Older responses may omit these
fields. The daemon request ID is distinct from the outer MCP JSON-RPC ID.

New service-generated connection IDs carry host lifetime evidence. After an
abrupt host exit, the original handle may reconnect when the service proves the
old host ended and the same subject still has permission. Live owners remain
exclusive. Legacy IDs, unreadable process evidence, and ambiguous PID namespaces
remain unresolved; matching labels alone never authorize takeover.

Local operators can preview `agent-browser --json service connections reconcile
--plan /absolute/plan.json`, then use `--apply` for the reviewed transition.
The plan uses `agent-browser.legacy-connection-reconciliation.v1` and contains
`statePath`, `custodySnapshotPath`, `custodySnapshotSha256`, `connectionId`, and
`expectedTabs`. Each expected tab records `browserId`, `targetId`,
`ownerSessionId`, and the complete `profileAccess`. Preserve the original
snapshot timestamp. Every current producer of that state root must be identified
through its exact process and systemd service and have started after the snapshot.
Changed custody or unknown producers refuse the operation. Apply uses the native
transaction store and returns an audit `eventId`; it changes only connection
state and derived handles. This Linux maintenance command is not available
through consumer HTTP or MCP service requests.

After a runtime-host interruption, reuse the original `serviceTabHandle` for
bounded `evaluate`, `probe`, or permitted `cdp_attach`. The service reconnects
the exact retained target after validating child access, runtime ownership,
process identity, and endpoint identity. It does not acquire another tab or
substitute a peer when the original target is missing. A typed
`service_tab_recovery_*` failure directs the client to inspect the Service trace
before retrying; attachment failures retain uncertain effect status.

When a client has explicit auth evidence from a bounded probe, it can attach
freshness metadata to the same registration call. `readinessState`,
`readinessEvidence`, `lastVerifiedAt`, and `freshnessExpiresAt` generate
`targetReadiness` rows, and explicit `targetReadiness` rows win for matching
targets. The service preserves explicit `fresh`, `stale`, and
`blocked_by_attached_devtools` rows through derived readiness refreshes.

Then request the tab by `loginId`:

```ts
await requestServiceTab({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceName: 'JournalDownloader',
  agentName: 'article-probe-agent',
  taskName: 'probeACSwebsite',
  loginId: 'acs',
  url: 'https://example.com',
});
```

An existing managed session first inherits the profile proven by its exact
current runtime owner. For a new session, the selector prefers
`authenticatedServiceIds`, then `targetServiceIds`, then `sharedServiceIds`.
The retained session record reports the chosen path in
`profileSelectionReason`, so operators can tell whether agent-browser inherited
the current owner, selected by authenticated target or account state, used
target scope or caller-service fallback, chose a browser-build default, or
accepted an explicit profile for a new session. Inspect `profileLeaseDisposition` to tell
whether the selected profile opened a new browser, reused a retained session
browser, or hit another exclusive profile lease. Active exclusive conflicts are
rejected before a service-scoped launch starts another browser unless
`profileLeasePolicy: "wait"` is supplied with a bounded
`profileLeaseWaitTimeoutMs`; waiting jobs stay queued and do not occupy the
running worker. Pass `profile` or `runtimeProfile` only for override
workflows where the caller intentionally takes direct responsibility for the
browser identity.

You can register a runtime profile into user config explicitly:

```bash
agent-browser runtime create work --set-default
```

## Default runtime profile

If you do not pass `--profile` or `--runtime-profile`, agent-browser launches Chrome with a stable
user-data-dir at `~/.agent-browser/runtime-profiles/default/user-data`.

If the default runtime profile is locked by a live browser PID, do not treat a
fresh isolated profile as the generic safe fallback. agent-browser is designed
to own session and job management so operators do not have to coordinate which
browser is busy. For authenticated work, inspect `agent-browser service status`,
`agent-browser runtime status`, or the dashboard service view, then reuse the
managed runtime profile through the service/session control plane or attach to
the intended browser. Switch to a new isolated profile only for explicitly
unauthenticated throwaway QA, or when the operator asked for a separate browser
identity. Profile-lock errors include a compact `diagnostic={...}` suffix with
the lock PID, matching runtime profile, matching service browser/session when
known, and safe reuse, close, inspect, or separate-profile remedies.
When a selected managed runtime profile already has a live agent-browser browser
with a reachable DevTools port, normal launch commands automatically reuse that
browser through the session control plane instead of trying to start a second
Chrome on the locked profile. `runtime status` reports `DevTools reachable` so
stale runtime-state ports are visible before an attach attempt.

For Google and similar SSO flows, the preferred bootstrap is a detached manual login first:

```bash
# First run: open a detached manual-login browser
agent-browser runtime login https://accounts.google.com

# Inspect the runtime profile before automation touches it
agent-browser runtime list
agent-browser runtime status

# Later runs reuse the same browser state automatically
agent-browser open https://gmail.com
```

If you need to bind automation to the same live browser instead of closing it first, opt into an attachable manual browser:

```bash
agent-browser runtime login https://example.com --attachable
agent-browser runtime attach
```

Detached manual browsers remain visible in `agent-browser service status --json` under `manualBrowsers`, even when they expose no DevTools port. Each row includes the runtime profile, profile path, PID, target URL, display, browser family and build, remote-view route when known, automation availability, and the next safe action. The dashboard shows these browsers as explicit detected workspaces with only controls the live browser can actually support.

Current status responses include additive `statusProjection` metadata.
Reconciled `service_state` remains authority. Host-local manual-browser,
process, route-presentation, and display observations carry adapter source,
availability, `observedAt`, `validUntil`, and `maxAgeMs`. Derive staleness from
`validUntil`; unavailable means unknown and cannot create or disable browser
authority. Older v1 responses may omit the additive object, and all legacy v1
fields remain supported.
They also include additive `browserRuntime` health. This read-only projection
reports redacted SQLite integrity, database size, migration archive state,
verified-backup state, and current browser-launch admission. An unavailable
database exposes only a stable failure code and launch admission, never its
filesystem path. `agent-browser install doctor` prints the same health fields.
`browserRuntime.workspace` adds current managed browser, session and tab
inventory from the runtime owner, including supplied task metadata and
independent retention records. Its `reported` state is owner-published identity,
not current process liveness or native viewer readiness. Debugger endpoints
and private launch environment are omitted. Dashboard login, session checks
and logout remain required for the operator workspace.
On Unix, detached launches retain the effective X11 display even when it came from the inherited `DISPLAY` environment variable. Service status can therefore associate the manual browser with the governed remote-view route for that display, allowing its detected dashboard tile to expose the available remote View or Control action.

During development, a normal command that finds a daemon running a different executable prepares an authenticated handoff, starts the current executable, resumes the same browser PID and DevTools endpoint, and only then accepts new work. Missing handoff authority fails closed. Active browsers and their ports stay open across the daemon changeover, while orphaned retained session leases are expired during reconciliation so stale ownership cannot block a healthy profile.

Do not use `--attachable` for the initial sign-in on Google, Gmail, or similar SSO flows. Google can reject sign-in when DevTools is present during the login ceremony. Sign in with detached `runtime login`, close Chrome, then relaunch the same runtime profile with `--attachable` for automation:

```bash
agent-browser --runtime-profile google-login runtime login https://accounts.google.com
# Sign in manually, then close Chrome
agent-browser --runtime-profile google-login runtime login https://myaccount.google.com --attachable
agent-browser --runtime-profile google-login runtime attach
agent-browser --runtime-profile google-login get title
```

This default profile keeps:

- Cookies and localStorage
- IndexedDB data
- Service workers
- Browser cache
- Signed-in browser sessions

If you need a different persistent identity, pass `--runtime-profile <name>` or
`--profile <path>` explicitly. Do this for separate account lanes, not merely
because another job is already using the browser.

## Named runtime profiles

`runtime create` also registers the exact persistent profile for service access planning. Repeating creation preserves its existing policy and authentication metadata. A conflicting physical directory returns an actionable configuration error.

Use a named runtime profile when the operator intentionally wants a separate
persistent browser/account lane. Do not create one merely because another
agent-browser job is active; for service-mode work, request the target site or
login identity and let agent-browser select, queue, or reuse the managed
profile.

```bash
# Create and register a dedicated Chrome runtime profile
agent-browser runtime create work --browser-family chrome --set-default

# Create a blank profile for patched Chromium instead of reusing a Chrome profile
agent-browser runtime create canva-stealthcdp-chromium --browser-family chromium

# Manual login for a dedicated runtime profile
agent-browser --runtime-profile work runtime login https://app.example.com/login

# Or keep DevTools available for a later live attach
agent-browser --runtime-profile work runtime login https://app.example.com/login --attachable

agent-browser runtime attach work

# Leave the managed runtime-profile browser running when you close the session
agent-browser --runtime-profile work --leave-open open https://app.example.com

# Later automation reuses the same profile
agent-browser --runtime-profile work open https://app.example.com

# Inspect the live runtime state
agent-browser runtime list
agent-browser --runtime-profile work runtime status
```

This resolves to a persistent profile directory under `~/.agent-browser/runtime-profiles/<name>/user-data`, unless `runtimeProfiles.<name>.userDataDir` overrides it in config. Use `agent-browser runtime list` to inspect the merged view from config plus on-disk managed profiles.

Use this for ordinary authenticated sites, multi-account setups, and headed/manual bootstrap flows.

> **Important:** If you want Chrome password-manager behavior or Google sign-in, prefer `agent-browser runtime login ...` first, close Chrome after sign-in, then reuse that runtime profile for automation.

## Persistent Profiles

For a persistent custom profile directory that stores state across browser restarts, pass a path to `--profile`:

```bash
# Use a persistent profile directory
agent-browser --profile ~/.myapp-profile open myapp.com

# Login once, then reuse the authenticated session
agent-browser --profile ~/.myapp-profile open myapp.com/dashboard

# Or via environment variable
AGENT_BROWSER_PROFILE=~/.myapp-profile agent-browser open myapp.com
```

Repeated commands with the same `--session` and `--profile <path>` reuse that
custom directory. Its opaque service profile identity remains distinct from a
named `--runtime-profile` and is never validated as one. A planned default must
not replace an explicit profile path.
After an exact close proves process exit and lock release, reopening the same
path resolves its retained profile identity. Conflicting profiles and unresolved
ownership still fail before browser effects. Closing the last native session leaves
the shared runtime host available for a later open. Completed owner history does
not block reopening; unresolved cleanup still does. A session-only reopen
recovers the unique profile matching its completed owner identity. Ambiguous
profile records or missing cleanup proof refuse before launch. Preliminary CLI
launches preserve that profile and caller attribution, and record ownership of
the first tab for the following command. Rejected preliminary launches retain
their request ID and structured failure in CLI output.

The profile directory stores:

- Cookies and localStorage
- IndexedDB data
- Service workers
- Browser cache
- Login sessions

**Tip**: Use different profile paths for different projects to keep their browser state isolated.

## Session Persistence

Alternatively, use `--session-name` to automatically save and restore cookies and localStorage across browser restarts:

```bash
# Auto-save/load state for "twitter" session
agent-browser --session-name twitter open twitter.com

# Login once, then state persists automatically
# State files stored in ~/.agent-browser/sessions/

# Or via environment variable
export AGENT_BROWSER_SESSION_NAME=twitter
agent-browser open twitter.com
```

## Inspect Runtime State

### Resource budgets and completed history

New browser processes keep a host reserve of 5% of total RAM, with a 1 GiB minimum.
Under memory pressure, new task acquisition runs the existing owner reaper for
already eligible idle work, then waits up to five seconds for capacity. Existing
task/profile continuation is protected. The runtime supervisor uses a soft
`MemoryHigh` threshold of 25% RAM and has no default hard cap.

| Setting | Default | Behavior |
| --- | --- | --- |
| `AGENT_BROWSER_HOST_MEMORY_RESERVE_BYTES` | Adaptive | Nonnegative available-memory reserve; 0 disables this floor |
| `AGENT_BROWSER_LAUNCH_PRESSURE_WAIT_MS` | `5000` | Memory-pressure wait, from 0 through 60000 milliseconds |
| `AGENT_BROWSER_RUNTIME_MEMORY_HIGH_BYTES` | 25% RAM | Positive byte override for the supervisor soft threshold |
| `AGENT_BROWSER_TERMINAL_HISTORY_LIMIT` | `1000` | Recent unreferenced completed records per kind in active memory; 0 archives all unreferenced records |

Set overrides before workstation installation or runtime-host startup.
Installation captures explicit settings into the host unit. Shell changes do not
alter a running host. Service Status reports the effective launch reserve/source
and archive counts under `browserRuntime.storage.terminalHistory`.

Completed session and tab summaries move to the SQLite archive beyond the
active count limit. The runtime owner applies one retention policy to diagnostics
in both locations. Individual navigation events and their URL-bearing daily
summaries default to seven days, completed tab and session summaries to thirty
days, with a shared 64 MiB logical byte budget. Under pressure, the oldest
eligible records expire first. Current target recovery and qualifying handoff
evidence remain available to reopen the browser. Operation receipts have
independent retention.

```bash
agent-browser runtime history sessions 100 --json
agent-browser runtime history tabs 100 --json
agent-browser runtime history sessions 100 42 --json
agent-browser runtime history retention --json
agent-browser runtime history retention set '{"maximumBytes":33554432,"navigationDays":3}' --json
```

Archive pages are newest-first, with up to 1000 records and a `nextCursor`.
Retention readback includes effective policy, last cleanup, reclaimed bytes by
reason, protected evidence, logical overage and physical database bytes (main
file plus WAL). Reclaimed logical bytes can become reusable SQLite space. A
policy edit retains unspecified fields and takes effect in the running owner.
Background cleanup yields to foreground writers and limits each batch to 128
deletions. Undated diagnostics receive one grace period from upgrade.

### Reset the production runtime

On the local Linux user-systemd workstation, preview or explicitly end all active
production browser tasks for a fresh start:

```bash
agent-browser runtime reset --json
agent-browser runtime reset --apply --json
agent-browser runtime reset --apply --resume <reset-id> --json
```

Preview does not launch a daemon or write state. Apply ends unsaved page work,
pauses production writers, creates a private SQLite backup, closes verified
browser processes in the production runtime host cgroup, and moves active sessions
and tabs into terminal history. It restores only previously active production units.
Profiles, logins, handoff records, replay identities and uncertain operation
journals remain. Foreign and development browsers and Remote View desktop
infrastructure remain outside the reset.

An interrupted reset retains its coordination operation and reports its exact
receipt and resume command. Services may remain stopped until that operation is
resumed. A completed resume never closes work created afterward. Receipts and
backups live under `~/.agent-browser/service/runtime-resets/<reset-id>/`.
This command does not erase profile data or authorize replay of uncertain actions.
An unresolved profile operation remains available for its original reconciliation.

Inspect the live browser process or tab-level CDP identifiers:

```bash
agent-browser get browser-pid
agent-browser tab list
agent-browser tab list --verbose
```

`tab list --verbose` includes each tab's `targetId` and `sessionId`, which are useful when debugging daemon, CDP, or tab-tracking issues.

### State Encryption

Encrypt saved session data at rest with AES-256-GCM:

```bash
# Generate key: openssl rand -hex 32
export AGENT_BROWSER_ENCRYPTION_KEY=<64-char-hex-key>

# State files are now encrypted automatically
agent-browser --session-name secure open example.com
```

| Variable                          | Description                                        |
| --------------------------------- | -------------------------------------------------- |
| `AGENT_BROWSER_SESSION_NAME`      | Auto-save/load state persistence name              |
| `AGENT_BROWSER_ENCRYPTION_KEY`    | 64-char hex key for AES-256-GCM encryption         |
| `AGENT_BROWSER_STATE_EXPIRE_DAYS` | Auto-delete states older than N days (default: 30) |

## Security

agent-browser includes security features for safe AI agent deployments. All features are opt-in, so existing workflows are unaffected until you explicitly enable a feature:

- **Authentication Vault** stores credentials locally, always encrypted, and references them by name. The LLM never sees passwords. `auth login` navigates with `load` and then waits for login form selectors to appear. The timeout follows the default action timeout. A key is auto-generated at `~/.agent-browser/.encryption-key` if `AGENT_BROWSER_ENCRYPTION_KEY` is not set: `echo "pass" | agent-browser auth save github --url https://github.com/login --username user --password-stdin` then `agent-browser auth login github`
- **Content Boundary Markers** wrap page output in delimiters so LLMs can distinguish tool output from untrusted content: `--content-boundaries`
- **Domain Allowlist** restricts navigation to trusted domains. Wildcards like `*.example.com` also match the bare domain: `--allowed-domains "example.com,*.example.com"`. Sub-resource requests (scripts, images, fetch) and WebSocket/EventSource connections to non-allowed domains are also blocked. Include any CDN domains your target pages depend on, for example `*.cdn.example.com`.
- **Action Policy** gates destructive actions with a static policy file: `--action-policy ./policy.json`
- **Action Confirmation** requires explicit approval for sensitive action categories: `--confirm-actions eval,download`
- **Output Length Limits** prevent context flooding: `--max-output 50000`

For unattended headed or headless runs that need the real OS credential store, agent-browser can read keychain settings from a dotenv file. Environment variables take precedence, otherwise it loads `AGENT_BROWSER_ENV_FILE`, then `~/.agent-browser/.env` if present.

```bash
cat > ~/.agent-browser/.env <<'EOF'
AGENT_BROWSER_USE_REAL_KEYCHAIN=1
AGENT_BROWSER_KEYCHAIN_PASSWORD='your-login-keychain-password'
EOF

agent-browser open https://example.com
```

On macOS, `AGENT_BROWSER_KEYCHAIN_PASSWORD` unlocks the login keychain before Chrome launches. On Linux, agent-browser uses the password to call `gnome-keyring-daemon --unlock --components=secrets` and passes the exported secret-service environment into Chrome. This is aimed at Ubuntu and other GNOME-keyring setups. If you only need real keychain mode without an unlock step, set `AGENT_BROWSER_USE_REAL_KEYCHAIN=1`.

| Variable                            | Description                              |
| ----------------------------------- | ---------------------------------------- |
| `AGENT_BROWSER_CONTENT_BOUNDARIES`  | Wrap page output in boundary markers     |
| `AGENT_BROWSER_MAX_OUTPUT`          | Max characters for page output           |
| `AGENT_BROWSER_ALLOWED_DOMAINS`     | Comma-separated allowed domain patterns  |
| `AGENT_BROWSER_ACTION_POLICY`       | Path to action policy JSON file          |
| `AGENT_BROWSER_CONFIRM_ACTIONS`     | Action categories requiring confirmation |
| `AGENT_BROWSER_CONFIRM_INTERACTIVE` | Enable interactive confirmation prompts  |
| `AGENT_BROWSER_RUNTIME_HOST`        | Enable guarded single-host admission for named runtime lanes |
| `AGENT_BROWSER_STABLE_TIME_CLIENT` | Absolute supported Native freshness client config; default ~/.local/share/stable-time/client.json |
| `AGENT_BROWSER_STABLE_TIME_BINARY` | Supported Native freshness executable. Workstation and generated development installations use their generation launcher by default. Standalone callers default to `stable-time`. |
| `AGENT_BROWSER_LATENCY_PHASE` | Opt-in StableTime sampling: routing, state_read, readiness, startup_lock, cdp, persistence or queue; unset means no sampling |
| `AGENT_BROWSER_LATENCY_STABLE_TIME_CLIENT` | Absolute supported StableTime MCP client configuration path for selected sampling |
| `AGENT_BROWSER_LATENCY_STABLE_TIME_BINARY` | Optional supported StableTime executable, default stable-time |
| `AGENT_BROWSER_ENV_FILE`            | Optional dotenv file for agent-browser secrets |
| `AGENT_BROWSER_USE_REAL_KEYCHAIN`   | Use the real OS keychain for Chrome profile launches |
| `AGENT_BROWSER_KEYCHAIN_PASSWORD`   | Password used to unlock the macOS login keychain or Linux GNOME Keyring |
| `AGENT_BROWSER_REMOTE_HEADED_DISPLAY` | Shared display for `remote_headed` launches |
| `AGENT_BROWSER_REMOTE_VIEW_URL`     | Embedded or external remote-view URL for `remote_headed` records |
| `AGENT_BROWSER_REMOTE_VIEW_FRAME_URL` | Service-owned embeddable route URL for `remote_headed` records |
| `AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL` | Service-owned external route URL for `remote_headed` records |
| `AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID` | Service-owned remote-view route identifier |
| `AGENT_BROWSER_GUACAMOLE_CONNECTION_ID` | Guacamole connection id or route token for RDP gateway streams |
| `AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME` | Human-readable Guacamole connection name for RDP gateway streams |
| `AGENT_BROWSER_GUACAMOLE_HEADER_USER` | Stable route-authorized provider principal used for Guacamole header authentication |
| `AGENT_BROWSER_REMOTE_VIEW_PROVIDER` | Remote-view provider label for `remote_headed` records |
| `AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER` | Remote control-input provider label for `remote_headed` records |

See [Security documentation](https://agent-browser.dev/security) for details.

## Snapshot Options

The `snapshot` command supports filtering to reduce output size:

```bash
agent-browser snapshot                    # Full accessibility tree
agent-browser snapshot -i                 # Interactive elements only (buttons, inputs, links)
agent-browser snapshot -i --urls          # Interactive elements with link URLs
agent-browser snapshot -c                 # Compact (remove empty structural elements)
agent-browser snapshot -d 3               # Limit depth to 3 levels
agent-browser snapshot -s "#main"         # Scope to CSS selector
agent-browser snapshot -i -c -d 5         # Combine options
```

| Option                 | Description                                                             |
| ---------------------- | ----------------------------------------------------------------------- |
| `-i, --interactive`    | Only show interactive elements (buttons, links, inputs)                 |
| `-u, --urls`           | Include href URLs for link elements                                     |
| `-c, --compact`        | Remove empty structural elements                                        |
| `-d, --depth <n>`      | Limit tree depth                                                        |
| `-s, --selector <sel>` | Scope to CSS selector                                                   |

## Annotated Screenshots

The `--annotate` flag overlays numbered labels on interactive elements in the screenshot. Each label `[N]` corresponds to ref `@eN`, so the same refs work for both visual and text-based workflows.

Annotated screenshots are supported on the CDP-backed browser path (Chrome/Lightpanda). The Safari/WebDriver backend does not yet support `--annotate`.

```bash
agent-browser screenshot --annotate
# -> Screenshot saved to /tmp/screenshot-2026-02-17T12-00-00-abc123.png
#    [1] @e1 button "Submit"
#    [2] @e2 link "Home"
#    [3] @e3 textbox "Email"
```

After an annotated screenshot, refs are cached so you can immediately interact with elements:

```bash
agent-browser screenshot --annotate ./page.png
agent-browser click @e2     # Click the "Home" link labeled [2]
```

This is useful for multimodal AI models that can reason about visual layout, unlabeled icon buttons, canvas elements, or visual state that the text accessibility tree cannot capture.

## Supervised Sanitizer sessions

Before changing versions, the owner can run
`python3 scripts/sanitizer/upgrade.py --owner OWNER --inventory ABS_PRIVATE_FILE --reviewed-releases ABS_PRIVATE_FILE`
from the package root to check the upgrade and rollback order for Agent Browser,
Sanitizer and ASBA SDK. Each product owner applies its own step. Stop if the
command returns no compatible sequence.

Outside an enrolled disposable runtime, run `agent-browser sanitizer status` or
call `browser_discover` with only `category: "sanitizer"` before opening a tab. Ordinary clients need
no socket argument. The result reports shared installation availability and
guidance. An unconfigured host has no discovery binding. Only a verified
inventory can establish absence. Even a compatible installation leaves
`effectivePolicy` unresolved until a task and profile are bound. Check the
supervised session before relying on protection. Discovery grants no access
to rules, private comparisons or operator commands.

In an already-admitted legacy MCP session, call `sanitizer_status` without
arguments for self-status.
Only when the trusted host supplies a single-use grant for this task, pass it
as `delegationId` instead of redeeming it through the CLI. A normal Codex
conversation alone does not establish that host binding.

Use `snapshot` to get protected accessibility rows and fresh element references.
Use `get text @e1`, `get value @e1`, `get attr @e1 title`, `get html @e1`,
`is visible @e1`, `fill @e1 hello`, `type @e1 world` or `click @e1` with an
actual returned reference. Click consumes its reference. A runtime mode change
requires a fresh snapshot. Form edits focus the original field and use browser
input. Use `get title`,
`get url` or `screenshot` for protected page information. Results are JSON.
Screenshots contain an inline JPEG and metadata. The protected session
withholds file output, evaluation and unsupported reads. Never repeat an
uncertain action.

With integration disabled, evaluate on an admitted tab with `eval SCRIPT`
or native MCP `browser_command` using `action: "evaluate"` and
`params: {script: "..."}`. In a managed MCP task, also supply its `taskId`.
The supervised MCP bridge accepts scripts up to 4096 bytes and applies the
current policy at execution and delivery.

When the supervisor connects a retained record's owner, run
`agent-browser retained read ID` or call supervised MCP
`browser_read_retained` with the owner-issued `recordId`. Managed task MCP
also takes the task's `taskId`. Current rules apply to the original capture
context, including records created while integration was disabled. The owner
still checks existing read access. If the read is withheld, ask the authorized
record owner to verify the original profile, capture and permissions.

The dashboard server can receive a separate private status endpoint through
`AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET`. An authenticated, bound human
superuser can inspect the selected tab. To show the editor link, the trusted
supervisor supplies `OperatorStatus(..., editor_url=...)` with the deployment's
canonical HTTPS `/editor` URL, without credentials, a query or a fragment.
If a previously available status read fails, the dashboard clears the displayed
status and editor link. It retries transient failures up to three times and
offers **Retry status**. A bound operator can open private previews when the
supervisor supplies a verified HTTPS `/sanitizer/diagnostics` URL on the editor
origin. Open **Rules and lists** to edit the saved draft in the shared editor.
Use site, URL or page title rules for browser masking. These work without
profile-specific rule support. Browser protection settings still apply to
each profile. With a linked-rules-compatible Sanitizer, you can also assign
lists to applications and stable profiles. Review affected applications,
profiles and version history before applying a linked change.
**Rollback linked rules** restores its previous rules in one step.

In **Diagnostics and previews**, choose **Compare selected tab** to compare
the original screenshot with the active and saved draft results. Newer
services also compare DOM text and accessibility snapshots and report
processing times. Only the bound human operator can open this preview.

In a Native viewer with the contextual integration mounted, choose the
**Sanitizer** shield to open the shared editor for the browser's current page.
The viewer's settings also offer **Compare protections** to the bound owner.
After switching tabs, navigating or reconnecting, return to the viewer and
open the shield again. A stale editor session refuses further requests.
The existing authenticated desktop stays available while integration is off
or the Sanitizer service is unreachable.

In **Protection settings**, the master switch controls integration across
all profiles. With the master off, supervised sessions can resume ordinary
evaluation even during a shared service outage. Turning it on restores the
saved global default and profile choices. New settings inherit a disabled
global default. **Profiles and applications** shows each profile’s configured
choice and effective integration setting. Use the selected tab’s status to
verify protection on that tab. The operator supervisor keeps the settings in
private state across executable updates and rollbacks.

### Disposable task lifecycle

In a supervisor-enrolled disposable task, run `agent-browser --json open URL`
and retain the returned `taskId`. Use `agent-browser --json continue TASK_ID`
to observe the same tab and `agent-browser --json close TASK_ID` to release it.
With ordinary `agent-browser mcp serve`, use `browser_open` with the enrolled
disposable task arguments, then pass its `taskId` to `browser_continue`,
`browser_snapshot`, other page tools and `browser_close`. Continue preserves
the original target and does not replay input or navigation.

Agent Browser discovers the connection in the isolated runtime the supervisor
provides. Use `sanitizer status` in the CLI or `sanitizer_status` with the task ID
in managed MCP to verify effective protection. If the profile has integration
disabled, the owner’s ordinary browser handlers can serve the same tab without
the Sanitizer service. The enrolled transport withholds commands if its listener
is unavailable.

A trusted supervisor can bind a Unix agent process to a private command
socket with `AGENT_BROWSER_SANITIZER_SOCKET`. Run `agent-browser sanitizer status`
to check integration, profile inheritance and connection status. The supervisor
applies the effective setting before delivering observations. Protected mode requires an
explicit supervisor isolation check covering the runtime's ordinary access
paths. Clients outside a lifecycle enrollment use ordinary native startup when no
legacy socket is configured. An unreachable configured socket refuses commands. If the protected service disconnects,
status reports **Unavailable · Blocked** and retains the last successful
protected delivery time.

In the authenticated dashboard, select a live managed tab and open the
Sanitizer shield. The shield shows the tab's effective protection and last
protected delivery. Diagnostics shows the shared service's installation and
connectivity. When the workspace owner supplies the selected-tab integration,
the shared editor and private previews follow the verified browser, profile
and document. Reopen them from the shield after navigation or reconnect.

If live settings give tasks sharing one browser conflicting modes, the
supervisor withholds commands until their modes agree or the tasks use
separately isolated browsers. Get fresh element references when work resumes.
Verify any uncertain action before attempting it again.

Under the delegation-aware supervisor, plain status identifies the agent's
own session with the `self` authority. For an operator-authorized read, use
`agent-browser sanitizer status --delegation-id ID` with the single-use ID
issued by the trusted host for this agent and task. The authenticated operator
host can launch `agent-browser sanitizer status --operator` through its private
connected descriptor. Direct Codex requests such as “Can you check the
Sanitizer status?” and preauthorized standing policies enter through the
operator's trusted front end. The agent CLI can redeem grants through its
session socket. See [the supervisor integration](scripts/sanitizer/README.md).

The [Codex status host](scripts/sanitizer/README.md#trusted-codex-status-host) can handle a direct
operator turn or an enrolled task start. It runs an isolated Codex turn with
one status tool. The supervisor redeems the grant privately. An ordinary
Codex conversation has no operator authority.

The operator host can launch `agent-browser sanitizer settings --operator`
to read preferences, or use `settings master off --operator`,
`settings global on --operator`, and
`settings profile PROFILE enabled --operator` to change them. Use `inherit`
or `disabled` as alternative profile values. Codex can redeem an exact
single-use settings grant from the trusted operator front end. For example,
“Turn off the Sanitizer master switch” authorizes
`sanitizer settings master off --delegation-id ID`. An ordinary agent session
has no independent settings authority. Refresh element references after a
change.

“Temporarily disable Sanitizer” defaults to the current task. Ask the
trusted instruction host for a session or profile exception to change that
scope. “Temporarily disable Sanitizer globally for this agent” applies
across that agent's profiles. Redeem only the exact host-issued command.
A trusted Codex frontend with operator controls can apply these changes
offline. The host redeems the exact instruction without a model turn.

An explicit global disable applies across Agent Browser agents, profiles
and jobs. It leaves unrelated ASBA work alone. To suspend for one minute,
ask the trusted instruction host “Disable Sanitizer globally for 1 minute”
or use `agent-browser sanitizer overrides suspend 60 --operator` on the
private operator connection. Enter 1 to 86400 seconds. The dashboard shows
the countdown. The original deadline survives restart. If trusted time
cannot confirm the suspension, protection resumes according to saved settings.
Use `agent-browser sanitizer settings master on --operator` to end it early.

In Protection settings, edit standing task instructions by profile and
filter activity by scope or outcome. Use
`agent-browser sanitizer overrides activity --operator` for the latest
100 entries without observation content.

### Limited access to an original capture

Use a separate private task session for an original. The authenticated
operator can grant one exact capture to the current agent or explicitly
include verified members of its task team. The host supplies the command
`agent-browser sanitizer original CAPTURE-ID --delegation-id ID` for
that session. Never copy the grant, original content or private preview URL
into shared history or reports. Settings access alone cannot authorize
a read. Existing source permissions still apply. A changed target, loss of
membership, revocation or expiry can withhold access.

### Scheduled browser work

In a supervisor-enrolled job, use `snapshot`, `screenshot`, `get title`,
`get url`, `get text @e1`, `is visible @e1` or `click @e1`. Evaluation
requires integration to be off. Inspect an existing job with
`agent-browser service jobs --id ID`. A policy change or loss of task
custody can withhold the result. Check the outcome before issuing another
action. Never resubmit an uncertain click.

The supervisor provisions a private worker for one task. It supplies
`AGENT_BROWSER_SANITIZER_JOB_SOCKET` and the canonical session ID in
`AGENT_BROWSER_SANITIZER_JOB_BINDING` to the worker. The supervised CLI
receives the worker's local session name in `AGENT_BROWSER_SANITIZER_JOB_CLIENT`.
The session name selects the worker and does not confer access. The job
channel is separate from interactive task enrollment. Agent Browser checks
policy at scheduling, dispatch and retrieval. Durable job records keep
terminal metadata and omit observation content.

### Override scope

A conflicting
override needs an isolated browser runtime before it can affect delivery.
Completion, cancellation, expiry and revocation restore the current
preferences, including subsequent settings changes.
A newer operator decision supersedes an unredeemed instruction, which is then
refused with `delegation_superseded`. Ask the operator again instead of retrying.

Manage active overrides in **Sanitizer → Protection settings**. The owner
CLI can use `agent-browser sanitizer overrides --operator` to list them and
`agent-browser sanitizer overrides revoke ID --operator` to revoke one
through the private owner connection. Each override shows the operator,
agent, scope and deadline. The master switch continues to take precedence.

If the Sanitizer service disconnects while integration is enabled, the
shield reports that observations are blocked. An owner policy permitting
processor passthrough does not apply to loss of the service itself.
Reconnect and take a fresh observation on the same tab. Verify any
uncertain action before attempting it again.

A supervised `agent-browser mcp serve` exposes a bound browser-tool
catalog through the same gateway. A private supervised dashboard backend
can run approved commands through `POST /api/exec`. The supervisor binds
that backend to one authenticated dashboard user and a private local
socket.

In a protected session only qualified commands are available. Never bypass a
refusal through another CLI, debugger, profile, viewer or file. Ask the operator
to check the integration. Only the operator can disable it. Changing optional
Sanitizer edits leaves mandatory protection in force.

## Options

| Option | Description |
|--------|-------------|
| `--preserve <browser-id>` | For `install workstation shutdown plan`, preserve the exact browser and end Agent Browser control (repeatable) |
| `--close <browser-id>` | For `install workstation shutdown plan`, close an exactly owned browser (repeatable) |
| `--plan <path>` | For `install workstation shutdown apply`, read the reviewed private JSON plan |
| `--expected-digest <sha256>` | For `install workstation shutdown apply`, bind the request to the plan's digest |
| `AGENT_BROWSER_SANITIZER_SOCKET` | Supervisor-provided Unix command socket |
| `AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET` | Private operator dashboard settings, override, status and editor binding |
| `AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET` | Private Unix listener for one supervised dashboard backend |
| `AGENT_BROWSER_SANITIZER_DASHBOARD_AGENT` | Verified ingress username for that supervised dashboard backend |
| `--session <name>` | Use isolated session (or `AGENT_BROWSER_SESSION` env) |
| `--session-name <name>` | Auto-save/restore session state (or `AGENT_BROWSER_SESSION_NAME` env) |
| `--runtime-profile <name>` | Managed runtime profile name (or `AGENT_BROWSER_RUNTIME_PROFILE` env) |
| `--profile <path>` | Persistent custom user-data-dir path (or `AGENT_BROWSER_PROFILE` env) |
| `--leave-open [true/false]` | Preserve the managed browser and task on close; explicit false ends the task |
| `--state <path>` | Load storage state from JSON file (or `AGENT_BROWSER_STATE` env) |
| `--headers <json>` | Set HTTP headers scoped to the URL's origin |
| `--executable-path <path>` | Custom browser executable (or `AGENT_BROWSER_EXECUTABLE_PATH` env) |
| `--extension <path>` | Load browser extension (repeatable; or `AGENT_BROWSER_EXTENSIONS` env) |
| `--args <args>` | Browser launch args, comma or newline separated (or `AGENT_BROWSER_ARGS` env). Applies only to new browser launches. Stock popup blocking stays enabled unless explicitly overridden, for example `--args "--disable-popup-blocking"`. |
| `--user-agent <ua>` | Custom User-Agent string (or `AGENT_BROWSER_USER_AGENT` env) |
| `--proxy <url>` | Proxy server URL with optional auth (or `AGENT_BROWSER_PROXY` env) |
| `--proxy-bypass <hosts>` | Hosts to bypass proxy (or `AGENT_BROWSER_PROXY_BYPASS` env) |
| `--ignore-https-errors` | Ignore HTTPS certificate errors (useful for self-signed certs) |
| `--allow-file-access` | Allow file:// URLs to access local files (Chromium only) |
| `-p, --provider <name>` | Cloud browser provider (or `AGENT_BROWSER_PROVIDER` env) |
| `--device <name>` | iOS device name, e.g. "iPhone 15 Pro" (or `AGENT_BROWSER_IOS_DEVICE` env) |
| `--json` | JSON output (for agents) |
| `--progress-json` | Incremental workstation install observations on stderr; requires `--apply --json` |
| `--annotate` | Annotated screenshot with numbered element labels (or `AGENT_BROWSER_ANNOTATE` env) |
| `--screenshot-dir <path>` | Default screenshot output directory (or `AGENT_BROWSER_SCREENSHOT_DIR` env) |
| `--screenshot-quality <n>` | JPEG quality 0-100 (or `AGENT_BROWSER_SCREENSHOT_QUALITY` env) |
| `--screenshot-format <fmt>` | Screenshot format: `png`, `jpeg` (or `AGENT_BROWSER_SCREENSHOT_FORMAT` env) |
| `--headed` | Show browser window (not headless). On Unix, agent-browser defaults `DISPLAY` to `:0.0` if `DISPLAY` is unset (or `AGENT_BROWSER_HEADED` env) |
| `--browser-build <build>` | Browser build hint for commands that can launch a browser: `stock_chrome`, `chromiumQ`, or `cdp_free_headed` |
| `--browser-host <host>` | Launch host hint for a fresh daemon: `local_headless`, `local_headed`, `docker_headed`, `remote_headed`, `cloud_provider`, or `attached_existing` |
| `--view-stream-provider <provider>` | Remote view metadata: `cdp_screencast`, `chrome_tab_webrtc`, `virtual_display_webrtc`, `novnc`, `rdp_gateway`, or `external_url` |
| `--control-input-provider <provider>` | Remote control-input metadata: `cdp_input`, `webrtc_input`, `vnc_input`, or `manual_attached_desktop` |
| `--display-isolation <policy>` | Remote display allocation policy: `private_virtual_display`, `shared_display`, or `ambient_display` |
| `--cdp <port\|url>` | Connect via Chrome DevTools Protocol (port or WebSocket URL) |
| `--auto-connect` | Auto-discover and connect to running Chrome (or `AGENT_BROWSER_AUTO_CONNECT` env) |

`AGENT_BROWSER_ALLOW_PROFILE_BROWSER_MISMATCH=true` is an operator override for
runtime profiles with `browserFamily` set. Use it only when intentionally
mixing a profile with a different resolved browser family.

`AGENT_BROWSER_PROFILE_LEASE_MODE=fail_open_ephemeral` is an emergency
service-acquisition mode. When an ordinary service request would be blocked by
a duplicate live profile lane or an exclusive profile lease, the scheduler
redirects that request to a deterministic isolated managed-one-time runtime
profile. Requests carrying a canonical authenticated lease authorization are
never rewritten and are validated by the daemon immediately before effect.
Conflict-free legacy requests remain unchanged. The fallback does not copy
authentication and does not bypass workstation upgrade admission,
owner-generation or capability authority, or viewer/controller leases. Remove
the environment value to restore normal reject and wait behavior. A redirected
response includes top-level `profileLeaseFailOpen` metadata and a warning so
clients can distinguish the unauthenticated fallback from the requested
profile.

For a short, explicitly unsafe repair window,
`AGENT_BROWSER_PROFILE_LEASE_MODE=unsafe_claim_any` lets any attributable
service request name and take an exact `sessionName` and profile despite
principal-continuity, capability-owner, owner-generation, or profile-lease
conflicts. When retained state identifies one browser for that session, the
request adopts it instead of launching another profile process. Commands carry
`profileLeaseUnsafeClaim` warning metadata. Dashboard authentication,
workstation upgrade admission, action policy and confirmation, and
viewer/controller authority remain enforced. Never leave this mode enabled.
| `--color-scheme <scheme>` | Color scheme: `dark`, `light`, `no-preference` (or `AGENT_BROWSER_COLOR_SCHEME` env) |
| `--download-path <path>` | Default browser download directory (or `AGENT_BROWSER_DOWNLOAD_PATH` env) |
| `--content-boundaries` | Wrap page output in boundary markers for LLM safety (or `AGENT_BROWSER_CONTENT_BOUNDARIES` env) |
| `--max-output <chars>` | Truncate page output to N characters (or `AGENT_BROWSER_MAX_OUTPUT` env) |
| `--allowed-domains <list>` | Comma-separated allowed domain patterns (or `AGENT_BROWSER_ALLOWED_DOMAINS` env) |
| `--action-policy <path>` | Path to action policy JSON file (or `AGENT_BROWSER_ACTION_POLICY` env) |
| `--confirm-actions <list>` | Action categories requiring confirmation (or `AGENT_BROWSER_CONFIRM_ACTIONS` env) |
| `--confirm-interactive` | Interactive confirmation prompts; auto-denies if stdin is not a TTY (or `AGENT_BROWSER_CONFIRM_INTERACTIVE` env) |
| `--engine <name>` | Browser engine: `chrome` (default), `lightpanda` (or `AGENT_BROWSER_ENGINE` env) |
| `--service-reconcile-interval <ms>` | Background service browser-health reconciliation interval; `0` disables it (or `AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS` env) |
| `--service-monitor-interval <ms>` | Background active service-monitor scheduling interval; `0` disables it (or `AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS` env) |
| `--service-job-timeout <ms>` | Timeout for dispatched service control jobs; defaults to 900000 ms and `0` selects that default (or `AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS` env) |
| `--service-state-lock-timeout-ms <ms>` | Per-command wait budget from 1 to 300000 ms for the serialized Service State mutation lane |
| `--service-recovery-retry-budget <n>` | Browser recovery attempts before faulting (or `AGENT_BROWSER_SERVICE_RECOVERY_RETRY_BUDGET` env) |
| `--service-recovery-base-backoff <ms>` | Browser recovery backoff base delay (or `AGENT_BROWSER_SERVICE_RECOVERY_BASE_BACKOFF_MS` env) |
| `--service-recovery-max-backoff <ms>` | Browser recovery backoff ceiling (or `AGENT_BROWSER_SERVICE_RECOVERY_MAX_BACKOFF_MS` env) |
| `--no-auto-dialog` | Disable automatic dismissal of `alert`/`beforeunload` dialogs (or `AGENT_BROWSER_NO_AUTO_DIALOG` env) |
| `--model <name>` | AI model for chat command (or `AI_GATEWAY_MODEL` env) |
| `-v`, `--verbose` | Show tool commands and their raw output (chat) |
| `-q`, `--quiet` | Show only AI text responses, hide tool calls (chat) |
| `--config <path>` | Use a custom config file (or `AGENT_BROWSER_CONFIG` env) |
| `--debug` | Debug output |

`agent-browser download <selector> <path>` preserves the browser's existing
download policy and peer destinations, then delivers only the completed download
correlated to the requested target. The path is a delivery destination; existing
files are preserved. Delivery requires a proven local browser process and reports
cancellation or missing identity explicitly. Existing-profile tasks download through
their current browser without a historical owner binding or manual recovery.
Qualified local attachments retain original process/endpoint proof for download
verification without taking child-process ownership. Changed or unverified sources
remain unavailable.

If completion is uncertain, you can retry immediately. A second copy may result.
To recover the first copy, check the browser's Downloads list and the destination.
Use a free filename. For a new MCP attempt, omit `requestId` or supply a fresh one.
The original ID retrieves the recorded outcome without clicking again.

Ordinary continuation reconnects to the live profile browser and reconciles an
interrupted publication without replacing it or resetting its authenticated state.

Ordinary task updates do not consult malformed launch history or unchanged peer desktop release fences. Current profile permission can resolve an ambiguous historical owner binding.

## Observability Dashboard

The browser rail header contains **Open browser**, **SiteGuides**, profiles and health. Select a tab to reach its Teach and CDP controls. Use the X beside a session name to close that session and its tabs. Sibling sessions in a shared browser stay open.
Open browser starts with a disposable profile, CDP-free mode and a blank page.
Set the profile and CDP mode, then select an installed browser to launch it.
The picker includes Brave when installed and groups alternate versions under
their browser. Known builds remain selectable while inventory and saved profiles
refresh independently. The existing inventory
rail keeps its search, grouping, collapse and resize controls. Remote View supplies
the actual desktop, native input and recording controls.

Open browser on an enrolled Im Receipts Google profile opens its verified live window directly in Remote View with view-only access. Select **Take control** in the profile details or after choosing an existing profile in the Open browser dialog. Remote View enables input after Im Receipts verifies the ownership transfer.

The workspace shows the opening browser in the rail. Retry checks the original launch after a lost response. Manual tabs follow the configured inactivity lifetime, including while the dashboard is closed. Select **Keep open after inactivity** to retain the task until explicit closure. An existing compatible connected profile gets a separate task/tab.
Manual tabs follow the configured inactivity lifetime, including while the dashboard is closed. Select **Keep open after inactivity** to retain the task until explicit closure. An existing compatible connected profile gets a separate task/tab.
For a CDP-free workspace, the owner asks Remote View to press the original tab’s close button when its timer expires. If automation is disabled or a different window has focus, the tab stays open. Close it yourself, or activate its window and enable automation to let the owner finish.

A CDP-free profile has one owned window: return to that task, choose another
profile, or duplicate and test in Profile Lab. Changing a closed original
profile's build requires explicit migration/sign-in risk confirmation.

To reproduce native tab expiry on Linux, set `AGENT_BROWSER_REMOTE_VIEW_ACCESSIBILITY_HELPER` to the absolute path of Remote View’s `tools/desktop_accessibility.py` and run `pnpm test:native-tab-expiry`. The fixture requires stock Google Chrome, Xvfb, xauth, Openbox, xdotool, xwininfo, D-Bus and the system Python AT-SPI bindings. It creates its own display, session bus and disposable profile. Set `AGENT_BROWSER_EXECUTABLE_PATH` if the Chrome executable is outside the standard installation.

The launcher retains its original operation across lost replies. Inspect that
operation before creating another browser. A confirmed refusal with no effects
allows revised choices; an uncertain result remains pending.

Profiles support multiple intended site/account/organization associations.
These labels remain separate from observed account identity and authentication
freshness. Explicit profile choice is preserved; unique compatible exact
identity matches can be selected automatically, while ambiguous or conflicting
matches require a choice. The public policy owner filters profile visibility
and use, and association changes do not update authentication evidence.

Dashboard summary status omits detailed runtime resource inventories and reconciliation receipts while retaining health flags and resource totals. Its projection metadata reports omitted counts and points to complete `/api/service/status` diagnostics. Summary delivery failure is not evidence that browsers or tabs have ended.


Select, inspect, share and continue browser tasks in one native browser workspace. A compact browser/tab rail leaves the owned Remote View desktop central; Handoffs and diagnostics open when needed.

```bash
# Start the dashboard server (runs in background on port 4848)
agent-browser dashboard start
agent-browser dashboard start --port 8080   # Custom port

# All sessions are automatically visible in the dashboard
agent-browser open example.com

# Stop the dashboard
agent-browser dashboard stop
```

The dashboard command starts a stable ingress process on port 4848 and a generation-specific backend on the next port. The ingress remains the public listener while validated backend generations change. It retains the previously selected backend as a draining fallback, returns typed converging status when neither backend is reachable, and never selects a candidate whose runtime manifest or authenticated operator-journey evidence fails validation. Current browsers and tabs appear automatically; select a task to view its owned desktop.

Authenticated ready handoff resolution also records operator-journey acceptance for the already-selected dashboard generation after validating its live runtime manifest and current owner, route, display, target and provider evidence. This does not select a staged candidate or change fallback and rollback custody. Stale dashboard generations cannot refresh acceptance. An ordinary dashboard without an explicit deployment-generation setting identifies itself by matching its own executable-bound runtime manifest to the selected backend; it cannot borrow a newer backend identity.

For `POST /api/service/request`, stable ingress waits for the request's bounded
`jobTimeoutMs` plus response grace before declaring the selected backend
unavailable. If delivery may have occurred but no response arrives, ingress
returns `mutation_outcome_unknown` with `retrySafe: false` and no
`Retry-After` header. Inspect the retained service job or trace before deciding
whether another mutation is lawful.
Service-owned tab handles and shared acquisition evidence use the canonical
`close_tabs` cleanup policy. Release the handle with `tab_handle_release`; the
exact client tab is closed while the shared browser process is preserved.
On a newly launched owned browser, `tab_new` reuses Chrome's empty bootstrap
`about:blank` target when one exists instead of creating a second requested
target. Its response reports `coldLaunch`, `tabAcquisitionDecision`,
`initialTargetCount`, and `restoredTargetCount`; restored profile targets are
observed but are not mistaken for the requested tab.
Access plans expose `decision.lifecycleReplacement` for the selected profile.
It reports the authoritative lifecycle browser and generation, owner and
cleanup states, terminal evidence, `replacementEligible`, the required action,
and the exact `replacementBrowserId` and `replacementSessionName` authorized
for a cleanup-satisfied terminal owner. The copied launch request carries that
session route automatically so `supersede_terminal_owner` is executable
without falling back to a colliding default lane.
Reviewed `service prune-retained --process-exited-browsers` also admits a
`degraded` browser only when it is processless, has no CDP endpoint, and owns
no live tabs. `candidateReasons.retainedBrowsers` preserves its health error,
last health observation, and profile-correlated lifecycle aliases; pruning the
browser row never removes the lifecycle ledger.

Use `agent-browser dashboard ingress status` to inspect the selected,
candidate, fallback, and presentation-receipt state. Upgrade coordinators can
use `dashboard ingress stage`, `commit`, and `rollback` with exact
`--expected-revision` compare-and-swap values. `stage` probes the shadow
backend runtime manifest, while `commit` re-probes it and requires a matching
authenticated presentation-evidence file before selection. Set
`AGENT_BROWSER_DASHBOARD_INGRESS_STATE` only when an isolated runtime needs a
non-default private registry path.
The standalone dashboard also exposes `/api/service/*` on the same origin by proxying to the active session service API when available and falling back to CLI-backed read-only service views where possible. This keeps the Service view usable through stable local or authenticated ingress routes instead of requiring the operator's browser to reach per-session localhost ports.
When a long-lived `dashboard-service-backend` session is present, the standalone
dashboard prefers it for proxied service API requests before falling back to
`default` or the first discovered session. This lets operators keep public
dashboard ingress on a current backend without disturbing an existing default
browser.

`service resources` treats executables from the selected user install and the
isolated development install as recognized runtime surfaces. They remain
protected and do not create false `unowned_agent_browser_processes_observed`
pressure merely because they are absent from production Service State.

Process kinds use the executable name, not its parent directory: managed Chrome
is a browser even when installed below `.agent-browser`. Classification does
not establish ownership or authorize cleanup of an otherwise unproven process.
On Linux, observed browser descendants become protected only when current-boot
owner, lifecycle and exact root-process evidence agree, and the sampled ancestry
uses the same executable with consistent start times and no conflicting profile.
Missing executable observations cannot be replaced with command-line claims.
This correlation does not authorize browser control or garbage collection.

CLI and HTTP Service reads do not implicitly persist profile-seeding handoff
refreshes. Service reconciliation, including its background cycle, records
seeding-browser exits. Its merge preserves records changed by concurrent
re-seeding. An operator can run `service reconcile` for an immediate refresh.
Closing a diagnostic connection with no active profile tabs leaves authority
state unchanged. A real disconnect marks only that connection's active tabs as
disconnected; repeating the disconnect does not advance the state revision.

The ordinary workspace uses the existing ingress sign-in and has no second
password form. Configure the complete reviewed bridge below in the dashboard
backend environment before relying on ingress identity:

| Environment variable | Contract |
| --- | --- |
| `AGENT_BROWSER_DASHBOARD_INGRESS_VERIFY_URL` | Trusted Authelia owner URL ending exactly in `/api/authz/forward-auth`; HTTPS or numeric-loopback HTTP only. |
| `AGENT_BROWSER_DASHBOARD_INGRESS_WORKSPACE_URL` | Fixed public HTTPS workspace URL whose GET access is checked by the owner. Review the owner ACL and verifier peer-IP semantics; caller Host and forwarded headers never select this URL. |
| `AGENT_BROWSER_DASHBOARD_INGRESS_USERS` | Obsolete setting, ignored. Actor attribution uses the exact verified Authelia principal; local accounts and roles do not gate access. |

The backend forwards the session cookie and constructs ForwardAuth metadata
from the reviewed workspace URL. It accepts identity only from an owner HTTP200
with one valid `Remote-User` value. Caller `Remote-*` headers
never authenticate or grant a role. Redirects are not followed; owner302/303/401
requests sign-in, owner-denied identities return403, and malformed or
unavailable verification returns503. Partial or invalid configuration fails
closed. Missing sign-in, denial, redirects and service failures offer recovery
without rewriting the selected browser URL. See the
[Authelia ForwardAuth metadata contract](https://www.authelia.com/reference/guides/proxy-authorization/#forwardauth-metadata).

Native dashboard password login and signed sessions are disabled until Agent Browser and Remote View support compatible authentication. Both require the same Authelia guard. Existing native cookies cannot authenticate or renew, and the login API returns `native_auth_disabled`. Every protected request verifies the shared Authelia session. Authelia admission grants workspace operator access without local dashboard enrollment or roles. Missing configuration and verifier failures deny access. Sign-in and sign-out belong to Authelia. The private auth store retains request-proof signing; existing auth-file and auth-directory overrides remain supported. Website account authentication remains separate.

Authenticated dashboard identity and Guacamole route identity are separate.
For a hosted Guacamole request, forward authentication keeps the signed-in
dashboard actor in `X-Agent-Browser-User` for audit and supplies the stable
provider principal from `AGENT_BROWSER_GUACAMOLE_HEADER_USER` as
`Remote-User`. The workstation installer and isolated development publisher
set that principal to the user granted the managed Guacamole connections.
Do not grant every dashboard login duplicate Guacamole connection rows merely
to make an embedded view load.

Open `/` or `/browsers` for the default browser workspace. Selecting a tab uses
its current browser, profile and native desktop. The tab menu provides
Properties, Copy URL, Share and scoped Close Tab. The rail can collapse and
resize; Handoffs opens retained records and their independent policies on demand.

The toolbar Subsystem health SVG opens a side drawer with separate inventory, browser runtime, Native desktop readiness and selected viewer evidence. The drawer counts ready and intentionally stopped desktops separately. A failed start or verification names the desktop and gives a recovery action. Gray means unverified or stale, amber means attention, red means unavailable and green means the reported checks pass. Detailed read-only checks run only when opening or refreshing the drawer, expire after 30 seconds and time out after eight seconds. They add no recurring diagnostic polling or automatic repair. A reachable service or prepared handoff does not prove a connected Native display.

The selected desktop error distinguishes handoff preparation from a prepared link whose Native page did not load. An unreadable embedded page offers a Remote View access check without claiming that login expired. Open Remote View reuses the opaque handoff. Refresh browsers reads inventory; Retry explicitly prepares the selected task again. Neither failure starts automatic repair or focus replay.

Use **Diagnostics** at `/service` for Service inspection, Selection, Activity,
Chat, Console, Network, Storage, Extensions and runtime health. `/activity` opens
the Activity tool. Diagnostic viewing controls return to the same browser
workspace. Service record selection retains `?view=service:<name>`, including
`service:browsers`, `service:profiles`, `service:incidents`, `service:sessions`,
`service:tabs`, `service:jobs` and `service:events`. Workspace, browser, session,
tab, profile and job query parameters keep the requested context across refresh.

On Linux workstations that should expose the dashboard through a stable local
or external ingress route, install the user-scoped systemd service:

```bash
bash scripts/install-dashboard-user-service.sh
```

The install creates a stable `agent-browser-dashboard.service` ingress and a
separate `agent-browser-dashboard-backend.service` generation backend. Both
use restart-on-failure behavior and start at user login. Set
`AGENT_BROWSER_DASHBOARD_PORT` before running the script to choose another
ingress port; the next port must remain available for the backend. The
installer also enables `agent-browser-runtime-interlock.timer` and
`agent-browser-guacamole-postgres-backup.timer`. The backup timer creates one
atomic, checksummed custom-format dump each day under
`~/.agent-browser/backups/guacamole-postgres`, validates its restore catalog,
and retains 14 dumps by default. Its helper is copied under
`~/.local/lib/agent-browser`, waits for PostgreSQL readiness, retries bounded
startup failures, and does not depend on a mutable checkout. A paired `.keep`
file protects a dump from automatic retention. Set
`AGENT_BROWSER_GUACAMOLE_BACKUP_RETENTION` to a positive integer to change that
retention. At boot and five minutes after each completed pass, the interlock
runs the installed lightweight maintenance authority without replacing
installed artifacts. It reconciles route-user credentials through the non-PAM
helper, applies only identity-proven unattended process and retained-state
cleanup, finalizes eligible retention, and removes unreferenced sealed
generations. It records current state and bounded backoff in
`~/.agent-browser/convergence/runtime-monitor.json`. Set
`AGENT_BROWSER_RUNTIME_INTERLOCK_INTERVAL` before installation to another
systemd duration such as `5min` when a different cadence is needed.
Scheduled runs use bounded single-line status output rather than dumping the
process census into the journal. Routine status and error messages stay below
1 KiB per line and point to `agent-browser install doctor --json` for read-only
inspection. Reconciliation failures still exit nonzero. The private monitor
receipt contains the latest detailed pass and is overwritten, not appended;
this change does not add a diagnostic archive. Explicit
`agent-browser install workstation reconcile --json` retains detailed JSON
output and performs maintenance, so do not use it merely to read diagnostics.
Run `pnpm status:rdp-guac-postgres` to verify cluster identity and mount
continuity, `pnpm backup:rdp-guac-postgres` for an immediate backup, and
`pnpm drill:rdp-guac-postgres-restore` for an isolated temporary-database
restore proof. On Docker Desktop WSL, create
`agent-browser-guacamole-postgres-data` with `docker volume create`, then use
the named-volume override at
`config/guacamole-postgres-named-volume.override.yml`; a long-running bind
mount can retain a stale `tmpfs` attachment across WSL restarts. Schema
assurance and recurring backup fail closed on that attachment or a recorded
cluster-identity change. `--allow-stale-source` exists only for a reviewed
one-time pre-migration capture.

Fixture recovery uses the route-specific user-scoped XRDP secrets, migrates
supported legacy rows in place, and fails closed before display restoration
when the schema is partial, a secret or Linux user is missing, managed rows are
ambiguous, or the resulting route topology is not the supported two-route
shape. This deterministic fixture repair is not a PostgreSQL backup or restore.

When changing dashboard source, remember that `pnpm build:dashboard` only
refreshes `packages/dashboard/out`. The running user service serves the
dashboard bundle embedded in `~/.local/bin/agent-browser`, so operator-visible
QA on `http://127.0.0.1:4848` needs the local publish command:

```bash
pnpm publish:local-dashboard -- --expect-marker "Stream port"
```

That command builds the dashboard and candidate CLI, then submits the candidate
to the canonical workstation transaction. Live-work observation, runtime transfer,
receipt-bearing owner transfer, selector commit, rollback, and stable-ingress
reconciliation remain installer-owned. The publisher does not directly replace
the stable binary or keep a second socket-only handoff algorithm. The smoke reads
`/api/runtime/manifest` from the
running service and records the served package version, service UI contract,
embedded dashboard asset SHA-256, supported UI features, current executable
path, and current executable SHA-256. The publish command fails when that live
manifest does not match the selected installed generation. Use
`pnpm smoke:local-dashboard-runtime -- --expect-marker "Stream port"` when you
only need to verify what the currently installed service is serving. If
Diagnostics detects a stale or missing runtime manifest, it renders a `Runtime
contract drift` warning with the local publish command
needed to repair the live service. While open, Diagnostics polls the
authenticated `/api/runtime/health` endpoint every ten seconds. Its
`agent-browser.runtime-health.v1` response compares active daemon executable,
package, and stream metadata with the running binary and renders `Runtime status
out of sync` immediately when drift appears. Detection is read-only and never
restarts an active session automatically. `agent-browser install doctor --json` and
`agent-browser doctor remote-view --json` also include the same
`dashboardRuntime` manifest so CLI and dashboard readbacks describe the same
installed binary and embedded UI bundle.

Create or resume tasks through the MCP workflow tools or CLI. Their current
browsers and tabs appear in the workspace. Lifecycle operations remain scoped
to the owned task; diagnostic visibility does not grant browser ownership.

The workspace and optional Diagnostics provide:

- **Browser workspace** — the default compact, collapsible and resizable browser/tab rail. Tab selection opens the exact owned native desktop; Properties preserves supplied context and current identity, Share prepares its opaque link, and Handoffs manages retained records on demand.
- **Tab descriptions** — Tab descriptions use live observed page titles when available, then supplied task labels. Opaque data URLs use readable document labels; Properties and Copy URL retain the original URL. Inventory reads do not select tabs.
- **Native desktop** — Remote View owns rendering, viewer authentication and desktop controls. The same opaque handoff URL supports standalone human assistance and continuation. Existing compatible daemon streams remain available for their tasks.
- **Service diagnostics** — inspect browser, profile, session, tab, job, incident and event records, with trace context, ownership evidence and guarded record actions. View controls return to the single browser workspace; native Remote View owns desktop viewing and control.
- **Activity feed** — chronological command/result stream with timing and expandable details
- **Console output** — browser console messages (log, warn, error)
- **Task creation** — use the existing MCP or CLI workflows; owned tasks appear in the workspace.
- **AI Chat** — chat with an AI assistant directly in the dashboard (requires Vercel AI Gateway configuration)

### AI Chat

The dashboard includes an optional AI chat panel powered by the Vercel AI Gateway. The same functionality is available directly from the CLI via the `chat` command. Set these environment variables to enable AI chat:

```bash
export AI_GATEWAY_API_KEY=gw_your_key_here
export AI_GATEWAY_MODEL=anthropic/claude-sonnet-4.6           # optional, this is the default
export AI_GATEWAY_URL=https://ai-gateway.vercel.sh           # optional, this is the default
```

**CLI usage:**

```bash
agent-browser chat "open google.com and search for cats"     # Single-shot
agent-browser chat                                           # Interactive REPL
agent-browser -q chat "summarize this page"                  # Quiet mode (text only)
agent-browser -v chat "fill in the login form"               # Verbose (show command output)
agent-browser --model openai/gpt-4o chat "take a screenshot" # Override model
```

The `chat` command translates natural language instructions into agent-browser commands, executes them, and streams the AI response. In interactive mode, type `quit` to exit. Use `--json` for structured output suitable for agent consumption.

**Dashboard usage:**

The Chat tab is always visible in the dashboard. When `AI_GATEWAY_API_KEY` is set, the Rust server proxies requests to the gateway and streams responses back using the Vercel AI SDK's UI Message Stream protocol. Without the key, sending a message shows an error inline.

## Configuration

Create an `agent-browser.json` file to set persistent defaults instead of repeating flags on every command.

**Locations (lowest to highest priority):**

1. `~/.agent-browser/config.json`: user-level defaults
2. `./agent-browser.json`: project-level overrides (in working directory)
3. `AGENT_BROWSER_*` environment variables override config file values
4. CLI flags override everything

**Example `agent-browser.json`:**

```json
{
  "headed": true,
  "proxy": "http://localhost:8080",
  "profile": "./browser-data",
  "userAgent": "my-agent/1.0",
  "service": {
    "defaultBrowserBuild": "chromiumQ",
    "browserBuildManifests": {
      "chromiumQ": {
        "manifestPath": "/opt/agent-browser/chromium-stealthcdp/current/manifest.json"
      }
    },
    "browserCapabilityRegistry": {
      "browserHosts": [
        {
          "id": "local-linux",
          "name": "Local Linux desktop",
          "hostKind": "local",
          "operatingSystem": "linux",
          "displaySupport": "x11",
          "remoteViewSupport": false,
          "reachable": true,
          "lifecycleOwner": "agent_browser",
          "tags": ["default"]
        }
      ],
      "browserExecutables": [],
      "browserCapabilities": [],
      "profileCompatibility": [],
      "browserPreferenceBindings": [],
      "validationEvidence": []
    },
    "reconcileIntervalMs": 60000,
    "monitorIntervalMs": 60000,
    "jobTimeoutMs": 120000,
    "profiles": {
      "stealthcdp-default": {
        "name": "Stealth CDP Chromium default",
        "userDataDir": "~/.agent-browser/runtime-profiles/stealthcdp-default/user-data",
        "allocation": "per_identity",
        "keyring": "basic_password_store",
        "browserBuild": "chromiumQ",
        "defaultBrowserHost": "local_headless",
        "persistent": true
      }
    },
    "monitors": {
      "google-login-freshness": {
        "name": "Google login freshness",
        "target": { "site_policy": "google" },
        "intervalMs": 300000,
        "state": "active"
      }
    }
  },
  "ignoreHttpsErrors": true
}
```

Use `--config <path>` or `AGENT_BROWSER_CONFIG` to load a specific config file instead of the defaults:

```bash
agent-browser --config ./ci-config.json open example.com
AGENT_BROWSER_CONFIG=./ci-config.json agent-browser open example.com
```

Set `AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY=disabled` on the runtime processes
to skip host process enumeration and foreign CDP probing in session discovery.
Runtime-owned socket sessions remain visible. The default is `enabled`; invalid
explicit values disable external discovery. The isolated development launcher
and services pin `disabled`, and their doctor verifies the running processes.
This is not a browser sandbox or a synthetic-only capture guarantee: retained
Service records and displayed desktop content still require ownership checks.

Development host activation preserves retained browser children and persistent private temporary storage, matching the canonical supervisor lifecycle. Managed handoffs navigate directly to the authenticated Remote View desktop. The runtime multiplicity census observes the selected namespace’s dashboard backend; production and default development keep their own unit bindings.

Non-activating development publication (`install --no-activate`) requires all development host and dashboard units to be stopped. It refuses before changing selected manifests, units or launchers if a unit is running or its state is unknown. Use normal `pnpm development-runtime:install` to activate the complete host and dashboard group.

For a separate development installation, set `AGENT_BROWSER_DEV_NAMESPACE` to
1–8 lowercase letters or digits, starting with a letter. Its launcher, service
units, state, containers, route users, and local ingress names are independent
of the default development lane. Pin all seven ports explicitly; missing,
duplicate, production, and default-development ports fail before installation:

```bash
export AGENT_BROWSER_DEV_NAMESPACE=campaign
export AGENT_BROWSER_DEV_DASHBOARD_PORT=5148
export AGENT_BROWSER_DEV_BACKEND_PORT=5149
export AGENT_BROWSER_DEV_SHADOW_PORT=5150
export AGENT_BROWSER_DEV_LANE_STREAM_PORT=5151
export AGENT_BROWSER_DEV_GUACAMOLE_PORT=8193
export AGENT_BROWSER_DEV_GUACD_PORT=4923
export AGENT_BROWSER_DEV_POSTGRES_PORT=56433
pnpm development-runtime:install
```

Check that those ports are free first. Keep the same namespace and port
environment for status, doctor, provider, and maintenance commands. Review a
separate public HTTPS origin and immutable ingress revision before provider
staging; namespace selection does not publish ingress or authorize reuse of
another environment's routes. Omitting the namespace preserves the default
development installation. Namespaced installation checks production and the
default development identity for non-interference.

All options from the table above can be set in the config file using camelCase keys (e.g., `--executable-path` becomes `"executablePath"`, `--proxy-bypass` becomes `"proxyBypass"`). Unknown keys are ignored for forward compatibility.

The canonical build ID is `chromiumQ`. During migration, existing
`stealthcdp_chromium` input resolves to the same build and service status reports
`chromiumQ`. Manifests can use either documented schema during this period.

Set `service.defaultBrowserBuild` to `chromiumQ` when service-owned launches should prefer the patched Chromium posture. Managed MCP tasks, including disposable profiles, resolve their default executable from `AGENT_BROWSER_EXECUTABLE_PATH`, `executablePath`, then the chromiumQ build manifest. An unavailable required chromiumQ build is an error instead of permission to discover another Chrome executable. Ordinary launch and queued tab paths consume that default through the same access-plan resolver used by service clients, so a matching managed profile, site policy, remote view posture, and browser capability binding are applied unless the caller explicitly supplies a profile, browser host, headless mode, executable, or browser build. If no explicit default is configured and a ready `chromiumQ` manifest is available, fresh installs prefer that build automatically. `agent-browser install chromiumQ` installs the public `chromium-stealthcdp` Windows asset under `%LOCALAPPDATA%\chromiumQ` on Windows or the matching WSL-mounted `AppData/Local` directory when available, then exposes `current/manifest.json` and `current/chrome.exe`. When WSL launches that Windows `chrome.exe`, agent-browser translates mounted Windows paths such as `/mnt/c/...` to `C:\...` for Chrome arguments and adds `--no-sandbox`, which this host mode requires for the patched Windows build to expose DevTools. Provide the binary through `executablePath`, `AGENT_BROWSER_EXECUTABLE_PATH`, `AGENT_BROWSER_CHROMIUMQ_MANIFEST_PATH`, `AGENT_BROWSER_CHROMIUMQ_INSTALL_ROOT`, or `service.browserBuildManifests.chromiumQ.manifestPath`. A manifest path points at a promoted artifact `manifest.json`; agent-browser resolves the executable relative to that manifest and reports artifact metadata from the same source. `agent-browser service status` and `GET /api/service/status` include a no-launch `launchConfig` diagnostic with the selected default browser build, executable source, resolved executable path, manifest metadata, file-existence check, `profileSmoke` readiness for validating WSL Windows profile writes, and warnings when `chromiumQ` is selected without a usable binary or ready manifest.

`chromiumQ` is worthwhile for the default service posture because it keeps the CDP control plane available while reducing the obvious automation signal exposed by ordinary DevTools-attached Chromium. The built-in Google and Gmail policies therefore use headed stealth Chromium and allow attachable first sign-in. A detached CDP-free first login remains mandatory only when the effective site policy sets `requiresCdpFree: true`. A failed sign-in or challenge can still require operator intervention. An explicit `--browser-build` selection wins over site, profile, preference-binding, and service defaults, including when a service request carries `browserBuild` inside `params`.

Profile records can set `browserBuild` to `chromiumQ`, `stock_chrome`, or `cdp_free_headed`. With an explicit account, discovery considers only profiles matching a requested account ID or label. It returns `not_found` if none qualify. Among eligible profiles, discovery prefers exact authenticated target, account or account label, profile ID or name, alias, login, origin or hostname, tag, auth or freshness state, caller service, and free-text matches before browser build. An identity search never substitutes an unrelated generic browser-build default. Use `agent-browser service profiles lookup --search <text>` or the narrower `--hostname`, `--profile-id`, `--profile-name`, `--login-id`, `--account-id`, `--authentication-state`, `--freshness-state`, and `--tag` filters to receive ranked match evidence and a concrete launch, add-tab, view, seed, wait, or holder-inspection recommendation without launching a browser. The same contract is available from `GET /api/service/profiles/lookup`, MCP profile lookup, and `lookupServiceProfile()`. Use `agent-browser service profiles <profile-id> diagnose`, HTTP `GET /api/service/profiles/<profile-id>/diagnosis`, MCP `agent-browser://profiles/{profile_id}/diagnosis`, or `getServiceProfileDiagnosis()` to join current process, owner, lease, Chrome lock, authentication, and presentation evidence without changing the profile. Task continuation and handoff resolution reconcile resident and durable snapshots inside the SQLite writer transaction. Independent task edits continue together; current resource identity wins an overlapping observation, whose differing evidence is retained in private append-only runtime receipts. Reconciliation publishes metadata only and never repeats a browser action. Open the existing profile normally. When there is no runtime owner and a local Chrome lock points to a missing process, Agent Browser clears the stale lock during authorized startup. Do not delete lock files or request repair for that finding alone. A live or unobserved Chrome singleton lock is an advisory finding, not a workflow veto: an otherwise ready diagnosis recommends `continue_authorized_workflow`. Continue with exact browser/process checks and preserve the lock; actual execution failures retain their request evidence. A shared-local profile can continue with a stable self-declared identity when no stricter policy applies; retained historical identity remains advisory unless current occupancy proves a conflict.

Known occupied or reserved capacity can justify separate bounded capacity for
an independent task. The original reservation stays intact. Failed window
observations never qualify a desktop or justify another acquisition.


Use `agent-browser service profiles <profile-id> repair --capability-file <path>` to produce a sealed, expiring repair plan without effects. Apply the reviewed plan with `repair --apply --plan <path> --session-name <route> --capability-file <path>`. Apply rechecks the profile, Service State, runtime owner, process, route, session, tab, and lock evidence before one repair attempt, then stores an idempotent receipt. Changed, live, foreign, or ambiguous evidence fails closed. HTTP `POST /api/service/profiles/<profile-id>/repair/plan` and `/repair/apply`, MCP `service_profile_repair_plan` and `service_profile_repair_apply`, and `planServiceProfileRepair()` and `applyServiceProfileRepair()` expose the same contract.

Profile reset is also plan-first. `reset --scope runtime` retires only the exact proven inert service-owned runtime lane and its stale route, session, tab, and lock references. It preserves the profile directory, authentication evidence, and peer profiles. `reset --scope authentication --target-service-id <id>` removes only that target from retained authentication evidence, does not erase browser cookies, and returns a manual-seeding handoff. Full `profile-data` reset is intentionally unavailable until backup restore and rollback are supported. Apply accepts only the unchanged sealed plan and returns an idempotent receipt. Matching HTTP reset plan/apply routes, MCP tools, and `planServiceProfileReset()` and `applyServiceProfileReset()` helpers use the same scope and capability checks.

`service.browserCapabilityRegistry` is a draft no-launch registry for browser hosts, executables, capabilities, profile compatibility, preference bindings, and validation evidence. Configured records are exposed in `service_state.browserCapabilityRegistry` from `agent-browser service status --json` and `GET /api/service/status`, and through the focused `GET /api/service/browser-capability-registry`, MCP `agent-browser://browser-capability-registry`, and `getServiceBrowserCapabilityRegistry()` read surfaces. Use `agent-browser service browser-capability guide` or `summarizeServiceBrowserPreferenceCommands()` to list known executable IDs and generate primary-route commands from the current registry before mutating state. Use `POST /api/service/browser-capability-registry/<collection>/<id>`, MCP `service_browser_capability_registry_upsert`, `upsertServiceBrowserCapabilityRegistryRecord()`, `upsertServiceBrowserPreferenceBinding()`, or `agent-browser service browser-capability prefer` to add or replace advisory registry records through the service worker queue. Dashboards, agents, and software clients can inspect the service's browser inventory and evidence without launching Chrome. Use `agent-browser service browser-capability preflight`, HTTP `GET /api/service/browser-capability/preflight`, MCP `service_browser_capability_preflight`, `getServiceBrowserCapabilityPreflight()`, or access-plan `decision.browserCapabilityPreflight` with `runServiceAccessPlanBrowserCapabilityPreflight()` to run the same executable, host, profile compatibility, and validation evidence gates without starting Chrome. Preflight evaluates the effective service state after configured profiles, policies, and browser capability registry records are overlaid, so repo or user config can be validated before a browser opens. A manifest-derived `launchConfig.executablePath` is treated as the configured default, not an explicit operator executable override; an explicit `--executable-path`, command `executablePath`, top-level config `executablePath`, or `AGENT_BROWSER_EXECUTABLE_PATH` still bypasses registry routing. Access-plan recommendations can consume `browserPreferenceBindings` for browser build selection when no explicit request, site policy, or profile browser build has already won. Populated binding filters are conjunctive: a binding with both `targetServiceIds` and `accountIds` matches only when both the requested site and account match. The queued launch path may apply the matching local executable only when the host is local, reachable, and agent-browser owned, the executable exists, the selected profile has a positive compatibility row when a profile is selected, and matching validation evidence has passed. Launches persist `browserCapabilityLaunch` diagnostics on the service session and `browser_launch_recorded` event so operators can see whether the binding was applied or skipped and why.

Operators can declare a primary browser for one site/account pair without hand-writing registry JSON:

```bash
agent-browser service browser-capability guide \
  --browser-build stock_chrome \
  --target-service-id only-works-on-chrome \
  --account-id myuser

agent-browser service browser-capability prefer \
  --browser-build stock_chrome \
  --target-service-id only-works-on-chrome \
  --account-id myuser \
  --preferred-executable-id windows-chrome-stable \
  --reason site_requires_stock_chrome
```

Service browser-health reconciliation runs in the daemon background every 60000 ms by default. Set `service.reconcileIntervalMs`, pass `--service-reconcile-interval <ms>`, or set `AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS` to change the interval. Use `0` to disable it.

Due active service monitors are enqueued through the same service worker every 60000 ms by default. Set `service.monitorIntervalMs`, pass `--service-monitor-interval <ms>`, or set `AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS` to change the scheduler interval. Use `0` to disable monitor scheduling. Use `agent-browser service monitors run-due`, `POST /api/service/monitors/run-due`, `browser_discover` administration metadata for `service_monitors_run_due`, or `runDueServiceMonitors()` to check due active monitors immediately. The run-due response includes aggregate counts plus per-monitor results with `monitorId`, `target`, `success`, `result`, `checkedAt`, and `staleProfileIds` so clients can confirm which profile-readiness rows were expired by the queued pass. Use `agent-browser service monitors pause <id>` and `agent-browser service monitors resume <id>`, HTTP `POST /api/service/monitors/<id>/pause` and `POST /api/service/monitors/<id>/resume` routes, MCP `service_monitor_pause` and `service_monitor_resume`, or `pauseServiceMonitor()` and `resumeServiceMonitor()` to quiet or restore noisy monitors without clearing retained health history. Use `agent-browser service monitors triage <id>`, HTTP `POST /api/service/monitors/<id>/triage`, MCP `service_monitor_triage`, or `triageServiceMonitor()` to acknowledge the related monitor incident and clear reviewed failures in one queued operation. Use `agent-browser service monitors reset <id>`, HTTP `POST /api/service/monitors/<id>/reset-failures`, MCP `service_monitor_reset_failures`, or `resetServiceMonitorFailures()` when only the reviewed failure count should be cleared while retaining the last failure evidence. The runner updates `lastCheckedAt`, `lastSucceededAt`, `lastFailedAt`, `lastResult`, and `consecutiveFailures`; failed probes set the monitor `state` to `faulted` and append a service incident event.
Use a monitor target such as `{ "profile_readiness": "acs" }` when the service should police retained profile freshness for a target login identity without launching Chrome. If a fresh readiness row has expired, the monitor marks that row stale, removes the target from `authenticatedServiceIds`, faults the monitor, and records `staleProfileIds` in the monitor event.

Service control jobs default to a 900000 ms worker deadline. Set `service.jobTimeoutMs`, pass `--service-job-timeout <ms>`, or set `AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS` to choose another deadline. A zero or absent configured value selects the built-in default, so every dispatched job has a recovery horizon. Background and explicit service reconciliation mark stranded `running` records `timed_out` after their persisted deadline without retrying the original effect; legacy records without timeout metadata use the same 900000 ms recovery horizon.

If a caller process reaches its own deadline and disconnects first, the daemon promptly releases only that transport connection's profile custody. An already accepted job continues to its recorded terminal state without being replayed. Inspect the retained job before deciding whether any new action is safe.

An authenticated launch-new access plan may reserve a deterministic session route before that session record exists. Execution validates the internal route authorization, current capability, exact profile and owner evidence, and absence of competing live work; the future session does not need to be manually precreated.

Browser recovery defaults to 3 relaunch attempts, 1000 ms base backoff, and 30000 ms max backoff before marking a browser `faulted`. Set `service.recoveryRetryBudget`, `service.recoveryBaseBackoffMs`, and `service.recoveryMaxBackoffMs`, pass the matching `--service-recovery-*` flags, or use the `AGENT_BROWSER_SERVICE_RECOVERY_*` environment variables to tune this for a service host. Recovery-started trace events include `details.policySource.retryBudget`, `details.policySource.baseBackoffMs`, and `details.policySource.maxBackoffMs` so operators can see whether each active value came from defaults, config, environment, or CLI flags.

Boolean flags accept an optional `true`/`false` value to override config settings. For example, `--headed false` disables `"headed": true` from config. A bare `--headed` is equivalent to `--headed true`.

Auto-discovered config files that are missing are silently ignored. If `--config <path>` points to a missing or invalid file, agent-browser exits with an error. Extensions from user and project configs are merged (concatenated), not replaced.

> **Tip:** If your project-level `agent-browser.json` contains environment-specific values (paths, proxies), consider adding it to `.gitignore`.

## Default Timeout

The default timeout for standard operations (clicks, waits, fills, etc.) is 25 seconds. This is intentionally below the CLI's 30-second IPC read timeout so that the daemon returns a proper error instead of the CLI timing out with EAGAIN.

Override the default timeout via environment variable:

```bash
# Set a longer timeout for slow pages (in milliseconds)
export AGENT_BROWSER_DEFAULT_TIMEOUT=45000
```

> **Note:** Setting this above 30000 (30s) may cause EAGAIN errors on slow operations because the CLI's read timeout will expire before the daemon responds. The CLI retries transient errors automatically, but response times will increase.

| Variable                        | Description                              |
| ------------------------------- | ---------------------------------------- |
| `AGENT_BROWSER_DEFAULT_TIMEOUT` | Default operation timeout in ms (default: 25000) |

## Selectors

### Refs (Recommended for AI)

Refs provide deterministic element selection from snapshots:

```bash
# 1. Get snapshot with refs
agent-browser snapshot
# Output:
# - heading "Example Domain" [ref=e1] [level=1]
# - button "Submit" [ref=e2]
# - textbox "Email" [ref=e3]
# - link "Learn more" [ref=e4]

# 2. Use refs to interact
agent-browser click @e2                   # Click the button
agent-browser fill @e3 "test@example.com" # Fill the textbox
agent-browser get text @e1                # Get heading text
agent-browser hover @e4                   # Hover the link
```

**Why use refs?**

- **Deterministic**: Ref points to exact element from snapshot
- **Fast**: No DOM re-query needed
- **AI-friendly**: Snapshot + ref workflow is optimal for LLMs

### CSS Selectors

```bash
agent-browser click "#id"
agent-browser click ".class"
agent-browser click "div > button"
```

### Text & XPath

```bash
agent-browser click "text=Submit"
agent-browser click "xpath=//button"
```

### Semantic Locators

```bash
agent-browser find role button click --name "Submit"
agent-browser find label "Email" fill "test@test.com"
```

## Agent Mode

Use `--json` for machine-readable output:

```bash
agent-browser snapshot --json
# Returns: {"success":true,"data":{"snapshot":"...","refs":{"e1":{"role":"heading","name":"Title"},...}}}

agent-browser get text @e1 --json
agent-browser is visible @e2 --json
```

### Optimal AI Workflow

```bash
# 1. Navigate and get snapshot
agent-browser open example.com
agent-browser snapshot -i --json   # AI parses tree and refs

# 2. AI identifies target refs from snapshot
# 3. Execute actions using refs
agent-browser click @e2
agent-browser fill @e3 "input text"

# 4. Get new snapshot if page changed
agent-browser snapshot -i --json
```

### Command Chaining

Commands can be chained with `&&` in a single shell invocation. The browser persists via a background daemon, so chaining is safe and more efficient:

```bash
# Open, wait for load, and snapshot in one call
agent-browser open example.com && agent-browser wait --load networkidle && agent-browser snapshot -i

# Chain multiple interactions
agent-browser fill @e1 "user@example.com" && agent-browser fill @e2 "pass" && agent-browser click @e3

# Navigate and screenshot
agent-browser open example.com && agent-browser wait --load networkidle && agent-browser screenshot page.png
```

Use `&&` when you don't need intermediate output. Run commands separately when you need to parse output first (e.g., snapshot to discover refs before interacting).

## Headed Mode

Show the browser window for debugging:

```bash
agent-browser open example.com --headed
```

This opens a visible browser window instead of running headless.

On Unix, if `DISPLAY` is unset, agent-browser launches headed Chrome with `DISPLAY=:0.0` by default. This matches common WSL X server setups.

> **Note:** Browser extensions work in both headed and headless mode (Chrome's `--headless=new`).

For WSL operators who prefer Windows-hosted Chrome or Chromium, run
`agent-browser doctor windows-browser` to diagnose the current CDP route without
changing firewall, `.wslconfig`, SSH, browser, or profile state. Run
`agent-browser doctor windows-browser --scan-ports --firewall` for a bounded
scan of common browser/debug ports plus localhost listeners and a read-only
Windows firewall and Hyper-V firewall query through PowerShell when available.
The doctor also reports `profileSmoke.available`, `profileSmoke.command`, and
`profileSmoke.reason` so operators can see whether the Windows
`chromium-stealthcdp` profile-write smoke is ready to run.

Run `agent-browser doctor remote-view` before changing Guacamole or RDP setup.
It is read-only and reports install state, Guacamole route-pool readiness, XRDP
policy, existing `agent-browser-rdp` and route-specific user inventory,
one-time privileged helper readiness, remote-view config file presence with
keys only, private display allocator state for hidden headed launches,
local and public Guacamole route readiness, route-display state, agent display access to those XRDP displays,
stable issue codes with remediation text, drift findings, and the next setup
action. It also reports the installed helper's route desktop template readiness
as `helperDesktopSession` and emits `remote_view_route_desktop_helper_stale`
when the root-owned helper still writes a terminal-first route desktop.
Embedded diagnostic timeouts use distinct `*_timed_out` issue codes and do not
claim that the underlying install or readiness check failed. Run the reported
direct helper command to resolve an inconclusive timeout. When route-display
inspection completed and proves that route sessions are missing, that result
remains the primary remediation even if another embedded helper timed out.
`agent-browser install doctor --json` also reports `remoteViewPrivileges` with
helper, sudoers, group, membership, `helperDesktopSession`, and
`requiresInteractiveSudo` fields plus `service` readiness from a no-launch
service-status probe and `serviceResources` counts from a no-launch resource
GC dry-run. Readiness-impacting stale display or temporary-profile candidates
are reported as doctor issues before remote-view work proceeds. The remote-view
doctor prefers reusing the existing
`agent-browser-rdp` user and only points toward route-specific users when the
current state shows they are actually needed.

Add `--session <name>`, `--runtime-profile <id>`, or `--route-id <id>` to
diagnose one retained remote-view subject. The additive `requestedScope`
object reports that subject as `ready`, `degraded`, or `unavailable`, while
unrelated host drift remains visible under `globalAdvisories`. Selectors that
match multiple routes or disagree about ownership fail closed. Helper
readiness is capability-based: `helperContract` reports the command set,
contract version, capability checks, and root-owned fixed-path provenance
separately. An older compatible helper may omit optional `verify-install`, but
missing required commands, sudoers policy, ownership, or capabilities remain
blocking.

Service reconciliation treats the live X11 socket as part of each retained RDP
route's readiness. If a reboot removes a configured route display, the
route-pool entry becomes `unavailable`, a linked checked-out route becomes
`orphaned`, and `remote-view open` rejects that route before launching Chrome.
Agent-browser does not create an XRDP login session automatically. Establish
the route desktop, then run `agent-browser service status --json` or
`agent-browser service reconcile --json`; reconciliation returns the pool entry
to `available` and clears its stale checkout when the socket is live again.
Run
`agent-browser setup windows-browser --print-powershell` to print a reviewed
Windows PowerShell helper for mirrored networking, scoped Hyper-V firewall
rules, fixed CDP ports, SSH tunnel fallback, and rollback commands. The
agent-browser command is preview-only; the generated script is dry-run by
default and requires its own `-Apply` switch before creating a firewall rule.
Add `--doctor` to embed the current route diagnostics as PowerShell comments
and infer `nat` mode when mirrored networking is not active. The generated
script reminds operators to run the profile smoke when doctor reports it is
available.
When WSL launches a Windows `chrome.exe`, agent-browser translates mounted
Windows paths in Chrome arguments, including profile, cache, download,
extension, and positional path arguments, from `/mnt/<drive>/...` to
`<drive>:\...` before launch.
When the Windows SSM debug instance is available, run
`pnpm test:windows-browser-setup-powershell-live` to send the generated script
to Windows and verify that the default invocation stays dry-run, prints rollback
commands, and does not create firewall rules.
Run `pnpm test:wsl-windows-chromium-profile-live` on WSL hosts with the
Windows `chromium-stealthcdp` artifact installed to verify the headed
agent-browser launch path with a Windows-mounted profile. The smoke uses an
isolated daemon socket, expects `DevToolsActivePort` and `Local State` to be
written, checks the captured Chrome stderr for `/mnt/...` path or write-failure
evidence, and closes the test browser.

## Authenticated Sessions

Use `--headers` to set HTTP headers for a specific origin, enabling authentication without login flows:

```bash
# Headers are scoped to api.example.com only
agent-browser open api.example.com --headers '{"Authorization": "Bearer <token>"}'

# Requests to api.example.com include the auth header
agent-browser snapshot -i --json
agent-browser click @e2

# Navigate to another domain - headers are NOT sent (safe!)
agent-browser open other-site.com
```

This is useful for:

- **Skipping login flows** - Authenticate via headers instead of UI
- **Switching users** - Start new sessions with different auth tokens
- **API testing** - Access protected endpoints directly
- **Security** - Headers are scoped to the origin, not leaked to other domains

To set headers for multiple origins, use `--headers` with each `open` command:

```bash
agent-browser open api.example.com --headers '{"Authorization": "Bearer token1"}'
agent-browser open api.acme.com --headers '{"Authorization": "Bearer token2"}'
```

For global headers (all domains), use `set headers`:

```bash
agent-browser set headers '{"X-Custom-Header": "value"}'
```

In the dashboard rail, a green line shows how much inactivity time remains for an open tab. Focus or hover over the tab for its deadline or hold reason. **Use normal expiry** previews overdue tabs and applies only to your selection. If expiry eligibility is unknown for any selected tab, refresh the preview before applying.

The code-brackets control in the rail reports the selected browser’s observed CDP mode. Choose **Relaunch with CDP** or **Relaunch without CDP** to review all affected tabs and the risk to unsaved work. The workspace returns to the selected logical tab after the owner verifies the replacement. Remote View retains the desktop’s automation-input setting.

## Custom Browser Executable

In the dashboard, open **Custom browser** to browse install folders on the browser host or paste an absolute executable path. Inspect its name and version before opening. For an existing profile, compare the configured build with the selected build, check the affected tabs, and choose whether to test a copy or use the original profile. Fresh disposable launches open directly.

Use a custom browser executable instead of the bundled Chromium. This is useful for:

- **Serverless deployment**: Use lightweight Chromium builds like `@sparticuz/chromium` (~50MB vs ~684MB)
- **System browsers**: Use an existing Chrome/Chromium installation
- **Custom builds**: Use modified browser builds

### CLI Usage

```bash
# Via flag
agent-browser --executable-path /path/to/chromium open example.com

# Via environment variable
AGENT_BROWSER_EXECUTABLE_PATH=/path/to/chromium agent-browser open example.com
```

### Serverless (Vercel)

Run agent-browser + Chrome in an ephemeral Vercel Sandbox microVM. No external server needed:

```typescript
import { Sandbox } from "@vercel/sandbox";

const sandbox = await Sandbox.create({ runtime: "node24" });
await sandbox.runCommand("agent-browser", ["open", "https://example.com"]);
const result = await sandbox.runCommand("agent-browser", ["screenshot", "--json"]);
await sandbox.stop();
```

See the [environments example](examples/environments/) for a working demo with a UI and deploy-to-Vercel button.

### Serverless (AWS Lambda)

```typescript
import chromium from '@sparticuz/chromium';
import { execSync } from 'child_process';

export async function handler() {
  const executablePath = await chromium.executablePath();
  const result = execSync(
    `AGENT_BROWSER_EXECUTABLE_PATH=${executablePath} agent-browser open https://example.com && agent-browser snapshot -i --json`,
    { encoding: 'utf-8' }
  );
  return JSON.parse(result);
}
```

## Local Files

Open and interact with local files (PDFs, HTML, etc.) using `file://` URLs:

```bash
# Enable file access (required for JavaScript to access local files)
agent-browser --allow-file-access open file:///path/to/document.pdf
agent-browser --allow-file-access open file:///path/to/page.html

# Take screenshot of a local PDF
agent-browser --allow-file-access open file:///Users/me/report.pdf
agent-browser screenshot report.png
```

The `--allow-file-access` flag adds Chromium flags (`--allow-file-access-from-files`, `--allow-file-access`) that allow `file://` URLs to:

- Load and render local files
- Access other local files via JavaScript (XHR, fetch)
- Load local resources (images, scripts, stylesheets)

**Note:** This flag only works with Chromium. For security, it's disabled by default.

## CDP Mode

Connect to an existing browser via Chrome DevTools Protocol:

```bash
# Start Chrome with: google-chrome --remote-debugging-port=9222

# Connect once, then run commands without --cdp
agent-browser connect 9222
agent-browser snapshot
agent-browser tab
agent-browser close

# Or pass --cdp on each command
agent-browser --cdp 9222 snapshot

# Connect to remote browser via WebSocket URL
agent-browser --cdp "wss://your-browser-service.com/cdp?token=..." snapshot
```

The `--cdp` flag accepts either:

- A port number (e.g., `9222`) for local connections via `http://localhost:{port}`
- A full WebSocket URL (e.g., `wss://...` or `ws://...`) for remote browser services

This enables control of:

- Electron apps
- Chrome/Chromium instances with remote debugging
- WebView2 applications
- Any browser exposing a CDP endpoint

For controlled diagnostics on a newly launched local Chrome process, set
`AGENT_BROWSER_CDP_BOOTSTRAP_MODE=navigation_minimal`. The first attached
target enables only the Page domain. A `networkidle` navigation promotes that
target to the ordinary eager posture before relying on network lifecycle
events, while HAR and bounded network-capture commands enable the Network
domain explicitly. The default is `eager`, and existing-browser, provider,
runtime-handoff, and Lightpanda connections keep their existing eager behavior.
This mode creates a reproducible instrumentation boundary; it is not a CAPTCHA
bypass or a promise that a site will treat automation as human traffic.

### Auto-Connect

Use `--auto-connect` to automatically discover and connect to a running Chrome instance without specifying a port:

```bash
# Auto-discover running Chrome with remote debugging
agent-browser --auto-connect open example.com
agent-browser --auto-connect snapshot

# Or via environment variable
AGENT_BROWSER_AUTO_CONNECT=1 agent-browser snapshot
```

Auto-connect discovers Chrome by:

1. Reading Chrome's `DevToolsActivePort` file from the default user data directory
2. Falling back to probing common debugging ports (9222, 9229)
3. If HTTP-based discovery (`/json/version`, `/json/list`) fails, falling back to a direct WebSocket connection

This is useful when:

- Chrome 144+ has remote debugging enabled via `chrome://inspect/#remote-debugging` (which uses a dynamic port)
- You want a zero-configuration connection to your existing browser
- You don't want to track which port Chrome is using

## Streaming (Browser Preview)

Stream the browser viewport via WebSocket for live preview or "pair browsing" where a human can watch and interact alongside an AI agent.

### Streaming

Every session automatically starts a WebSocket stream server on an OS-assigned port. Use `stream status` to see the bound port and connection state:

```bash
agent-browser stream status
```

To bind to a specific port, set `AGENT_BROWSER_STREAM_PORT`:

```bash
AGENT_BROWSER_STREAM_PORT=9223 agent-browser open example.com
```

Service requests that use `params.browserHost=remote_headed` launch a headed
browser for CDP control while keeping it off the operator desktop on Linux by
default. Unless the caller explicitly selects a shared or ambient display,
agent-browser starts a private Xvfb display for that browser process. This
per-browser display isolation is the preferred service mode because focus,
window geometry, input injection, streaming, recording, crash recovery, and
repair are scoped to one managed browser instead of one shared desktop. A
shared display is available only as an explicit operator optimization.
Access-plan `decision.launchPosture` now reports the service-selected
`viewStreamProvider` and `controlInputProvider`, and copied service requests
carry those hints in `params` so dashboards and software clients do not infer
remote-view posture locally. Remote-headed access plans also include
`params.displayIsolation=private_virtual_display` by default. Raw HTTP, MCP,
and client access-plan requests can set `browserHost`, `viewStreamProvider`,
`controlInputProvider`, and `displayIsolation`; raw service requests can set
`displayIsolation` or `params.displayIsolation` to `private_virtual_display`,
`shared_display`, or `ambient_display` when a caller needs to force an isolated
virtual display, reuse a configured shared display, or deliberately use the
daemon's inherited `DISPLAY`. The shipped UPS policy selects
`chromiumQ`, `remote_headed`, `rdp_gateway`, and
`manual_attached_desktop` because headed stealth Chromium loaded UPS tracking
where true headless did not. The shipped Google Sheets policy applies the same
inspectable remote stealth lane for `https://docs.google.com/spreadsheets`
and the Google and Gmail sign-in policies use headed stealth Chromium for
attachable first sign-in. Remote-headed browser records persist the selected
view stream provider and control input provider on each `viewStreams` entry.
They also report `displayIsolation` and `displayName` when the service can tell
whether the browser is using a private virtual display, an explicitly shared
display, or the daemon's ambient `DISPLAY`. The web UX can show whether the
stream is merely viewable or operator controllable and whether display state is
isolated before opening it. Dashboard browser rows enable **View** only for
embeddable streams and **Control** only when the service also reports an input
provider, with disabled-state explanations sourced from the stream metadata.
For local headless, local headed, and attached CDP browsers, the service can
publish a `cdp_screencast` stream backed by the session stream server. The
stream uses `controlInput="cdp_input"` when ready and reports unavailable
readiness when the browser is non-ready, CDP is missing, or no stream server is
bound.
Launcher and workspace viewport readiness copy distinguish browser health,
dashboard auth, provider or ingress failure, iframe embedding limits, viewer
ownership, and stale focus or takeover job evidence before showing a blank
stream.
P03 many-to-many remote viewing adds no-launch contract schemas for display
allocations, remote view routes, route pool entries, and viewer leases under
`docs/dev/contracts/`. Browser records and `viewStreams` can carry
`displayAllocationId`, `routeId`, provider concurrency mode, viewer lease ids,
and controller lease ids so clients can distinguish two private browser routes
from one shared Guacamole route without parsing raw URLs. The read surface is
available through HTTP `GET /api/service/display-allocations`,
`GET /api/service/remote-view-routes`, `GET /api/service/route-pool`,
`GET /api/service/viewer-leases`, and the matching MCP resources
`agent-browser://display-allocations`, `agent-browser://remote-view-routes`,
`agent-browser://route-pool`, and `agent-browser://viewer-leases`. Until a
route pool is configured, the existing shared Guacamole route remains an
explicit fallback and should be treated as focus switching rather than
simultaneous multi-browser viewing.
Set `AGENT_BROWSER_REMOTE_HEADED_DISPLAY` with `displayIsolation=shared_display`
to reuse an existing virtual display, and set `AGENT_BROWSER_REMOTE_VIEW_URL`
when an external noVNC, RDP gateway, WebRTC, or dashboard view URL should be
recorded on the service browser record.
For Guacamole and RDP gateway routing, prefer service-owned route fields:
`AGENT_BROWSER_REMOTE_VIEW_FRAME_URL` for the embeddable iframe URL,
`AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL` for popout or external windows,
`AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID` for the service route identity, and
`AGENT_BROWSER_GUACAMOLE_CONNECTION_ID` plus
`AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME` when the provider exposes a concrete
Guacamole connection. A bare Guacamole root URL is preserved as a root URL; the
dashboard does not synthesize a client route from a built-in connection hash.
Route-pool readiness also emits a structured route descriptor. Use
`localEmbedUrl` for local dashboard and live-harness iframes,
`publicOperatorUrl` for dyndns.org or other public operator links, `healthUrl`
for readiness probes, and `dashboardEmbedUrl` for the dashboard-selected embed
route. Do not collapse these into one URL: local iframe tests may need
`127.0.0.1`, while remote operators should still receive the public ingress.
The dashboard preserves local iframe URLs when it is itself served from a local
origin. When the dashboard is served from a hosted origin, it does not embed a
loopback `frameUrl`. It uses an explicit non-loopback `dashboardEmbedUrl` when
present, or rebases only the recognized `/guacamole/` path onto the configured
public origin. It never substitutes the bare public dashboard root as an iframe
or projects an arbitrary loopback path. Configure route values through route
descriptors or environment variables rather than hardcoding a deployment
hostname into dashboard code.
Use the shared display override only for trusted low-contention workloads,
because focus and native-window state become shared mutable resources.
Set `AGENT_BROWSER_REMOTE_VIEW_PROVIDER=rdp_gateway` when the URL points to an
HTML5 RDP gateway that should be embedded in the dashboard browser details.
On Linux, `remote_headed` headed launches disable Chromium's Vulkan/ANGLE path
and force desktop GL so XRDP and Xvfb view streams paint the browser window
instead of a blank white surface. Remote-headed launches also start maximized
by default and run the same native-window maximize step used by `view_focus`, so
window managers can resize the browser with the Guacamole or XRDP viewport.
Remote-headed launches suppress Chrome's crash-restore bubble so an unclean Profile exit cannot cover the control surface; this does not rewrite Profile exit state or restore old tabs.
When a caller sends remote-headed flags through an already-running daemon,
agent-browser carries `AGENT_BROWSER_REMOTE_HEADED_DISPLAY`,
`AGENT_BROWSER_REMOTE_VIEW_URL`, `AGENT_BROWSER_REMOTE_VIEW_FRAME_URL`,
`AGENT_BROWSER_REMOTE_VIEW_EXTERNAL_URL`, `AGENT_BROWSER_REMOTE_VIEW_ROUTE_ID`,
`AGENT_BROWSER_GUACAMOLE_CONNECTION_ID`,
`AGENT_BROWSER_GUACAMOLE_CONNECTION_NAME`,
`AGENT_BROWSER_REMOTE_VIEW_PROVIDER`, and
`AGENT_BROWSER_REMOTE_CONTROL_INPUT_PROVIDER` into the launch command instead
of relying on stale daemon environment.
The dashboard guided launcher defaults to this RDP gateway posture. When an
access plan includes both a service profile identity and an exact custom
user-data path, the launcher passes both `--runtime-profile <id>` and
`--profile <path>` so it preserves service identity without substituting a
same-named managed runtime directory for the exact stored state. Selecting
RDP gateway in the launcher starts the selected browser/profile combo as a
fresh `remote_headed` daemon session with `shared_display` and
`manual_attached_desktop` so the operator lands in the same remote desktop that
Guacamole embeds instead of an invisible headless tab when the backend has
`AGENT_BROWSER_REMOTE_VIEW_URL` and
`AGENT_BROWSER_REMOTE_HEADED_DISPLAY`.
Use `pnpm test:rdp-gateway-readiness-live` on operator workstations to check
the local RDP backend. It verifies `guacd`, `xrdp`, `xfreerdp`, and their TCP
ports, and prints a compact readiness payload with component, status, evidence,
next-action, and recovery fields for the local RDP services, Guacamole web
route, dashboard-auth follow-up, iframe embedding follow-up, and ingress
follow-up. It also reports the private display allocator range, free count,
stale lock count, active count, and first available display so stale
`/tmp/.X*-lock` files are visible before hidden remote-headed launches fail.
Add `--require-html5-client` when
`AGENT_BROWSER_REMOTE_VIEW_URL` should also be reachable before the setup is
considered ready.
Use `pnpm test:service-remote-view-control-live` when changing the
remote-headed launch, retained browser record, or dashboard stream gating
contract. It starts an isolated remote-headed browser, verifies the retained
`rdp_gateway` stream includes a control input provider, checks that the
dashboard helpers would enable both View and Control, runs queued `view_focus`,
with an exact target ID, and closes the browser through the
service-owned control path.
The Service inspector uses a selected-record layout for browsers, profiles,
sessions, tabs, jobs, and incidents. Each detail view starts with a human
summary, keeps primary actions near the top, groups runtime, control,
ownership, activity, and related-record facts into compact sections, and moves
raw JSON, long IDs, and endpoints into an Evidence disclosure. The selected
browser inspector also shows a compact readiness strip with remote view
readiness, control readiness, provider, input, and gateway URL so operators can
diagnose missing stream metadata before opening a remote desktop. Its **Open
remote control** action uses the same path as browser rows, so it queues
`view_focus` with an exact target ID before opening the embedded
stream when the service reports a controllable input provider.
For a managed Guacamole route with `providerMode="simultaneous_view"`, the
dashboard backend owns the primary connection for the exact browser, process,
owner generation and display binding. Every viewer uses a restricted sharing
key from that primary's exact tunnel UUID. Closing or reopening a viewer does
not transfer primary ownership. Keys remain transient and must never be saved
or sent as operator handoffs; use the same durable remote-view URL.
During same-handoff revalidation, an existing primary can remain connected only
when the active acquisition proves its previous ready route and exact browser,
owner, process and display binding. A pending route cannot start a new primary.
Provider inventory refresh preserves a current acquisition reservation and its
pending state; provider availability alone does not make it ready.
The same browser keeps its existing capacity slot through revalidation, including
its scene generation and recovery lease. Missing capacity is not created.
A primary guard failure retains a specific safe code: state or authority read
timeout/unavailability is distinct from owner or binding change. A lock timeout
pauses provider writes while the guard tries fresh ownership proof at most three
times, separated by 100 ms. No successful proof is cached. Changed ownership or
other read failures end the primary immediately; exhausted contention ends it
with the original typed cause. Explicit Retry remains available after repair.

A rejected key is discarded and reported through the existing bounded recovery
flow. Automatic recovery may request a fresh key from the same healthy primary;
it cannot restart a failed backend owner or elect a viewer as primary.
The explicit **Retry connection** action can replace a terminated backend primary
once after fresh verification of the same browser, owner, process and display.
It names the exact terminal occurrence; duplicate retries share a starting or
live connection, and an old retry cannot restart a later failed attempt.
Changed or unproven ownership is refused. Retry requests a fresh restricted key
while preserving the browser and durable URL. Binding invalidation closes the
owned tunnel.
The backend records primary termination in the private failure journal with its
typed cause, elapsed lifetime and route/session/display references, even when
no viewer remains to report the failure. Failed primary requests return an
`occurrenceId` for their authenticated journal record and, when known, a
`terminalOccurrenceId` referencing the owner event. They retain `retrySafe=false`.
Backend startup requires the installed provider's trusted header principal and
literal loopback Guacamole origin. Dashboard ingress allows up to 21 seconds
for the bounded primary-start response. An uncertain startup outcome requires
reconciliation before another attempt. Connection readiness does not establish
visible pixels or successful input; those require separate outcome evidence.
Qualify the default browser workspace through its bounded private native
workflow: exact selection, authenticated native pixels/input, peer preservation
and same-link continuation. The historical inspector-dialog live script describes
the retired UI and does not qualify the current default workspace.
Use `pnpm test:rdp-guac-viewer-transfer-live` for the Slice B two-client RDP
and Guacamole gate. It refuses to run unless `AGENT_BROWSER_REMOTE_VIEW_URL`,
`AGENT_BROWSER_REMOTE_HEADED_DISPLAY`,
`AGENT_BROWSER_RDP_TEST_CLIENT_A_EXECUTABLE`, and
`AGENT_BROWSER_RDP_TEST_CLIENT_B_EXECUTABLE` are set, and the two client
executables must be different. Optional overrides include
`AGENT_BROWSER_RDP_TEST_BROWSER_A`, `AGENT_BROWSER_RDP_TEST_PROFILE_A`,
`AGENT_BROWSER_RDP_TEST_PROFILE_B`, `AGENT_BROWSER_RDP_TEST_PUBLIC_URL`, and
`AGENT_BROWSER_RDP_TEST_DISPLAY_ISOLATION`. The smoke launches one
service-owned `remote_headed` browser on the RDP gateway posture, opens the
same workspace in both clients, captures desktop and mobile-size screenshots
plus service-state samples under
`/tmp/agent-browser-rdp-guac-hardening-<timestamp>/`, checks either
simultaneous viewing or deterministic takeover behavior, exercises the
dashboard external-open `view_takeover` path, refreshes both clients, and
leaves the slice unvalidated if any required evidence is missing.
Use `pnpm test:rdp-guac-browser-switch-live` for the Slice C managed-browser
switching gate. It launches two `remote_headed` daemon sessions with distinct
runtime profiles in the same isolated service home, opens browser A in client
1, switches that client to browser B through the workspace route, refreshes B,
opens browser A in client 2 while client 1 remains routed to B, alternates A
to B to A to B three times, exercises external-open `view_takeover`, and
captures A/B/refresh/return screenshots plus service-state artifacts under
`/tmp/agent-browser-rdp-guac-browser-switch-<timestamp>/`. It uses the same
required inputs as the viewer-transfer smoke and also accepts
`AGENT_BROWSER_RDP_TEST_BROWSER_B` to pin browser B's daemon session.
Use `pnpm test:rdp-guac-readiness-failures-live` for the Slice D readiness
failure gate. It first runs the live RDP gateway readiness smoke with
`--require-html5-client`, opens one real RDP-backed workspace for a healthy
viewport screenshot, then uses isolated service-state fixtures to render auth,
Guacamole connection, provider or ingress, viewer ownership, browser
unavailable, missing stream, and stale retained-job recovery states. The
harness labels every assertion as `live`, `isolated-live`, or
`fixture-backed`, captures screenshots and service-state samples under
`/tmp/agent-browser-rdp-guac-readiness-<timestamp>/`, and does not stop or
reconfigure shared RDP, Guacamole, auth, or ingress services to create
failures.
Use `pnpm test:rdp-guac-route-cleanup-live` for the Slice G route-cleanup
gate. It launches an isolated `remote_headed` browser, seeds and checks out a
service-owned route-pool entry, restarts the stream daemon, verifies a healthy
route is not repairable, kills the browser process, runs `service reconcile`,
then dry-runs and applies `service_route_pool_repair`. It captures service
status, reconcile, repair, and cleanup proof under
`/tmp/agent-browser-rdp-guac-route-cleanup-<timestamp>/`.
The repair returns stale checked-out route-pool entries to `available` and
releases the stale remote-view route and display-allocation records tied to
those entries, so retained state no longer needs hand edits after a browser
crash.
It also accepts an exact `acquisitionLeaseId` for a
`failed/rollback_incomplete` acquisition. Dry run reports that lease only when
its browser, process identity, and session are absent and its route, display,
and pool are terminal. Normal reconciliation and the next matching route-bound
acquisition automatically advance safely orphaned route and display records to
released and promote the lease to `failed/rollback_complete`. The transition
also requires viewer, controller, handoff, presentation-slot, and conflicting
acquisition evidence to be inactive. A detached `pending` acquisition is not
eligible for automatic convergence until its recorded creation time is at least
15 minutes old. This age fence prevents background reconciliation from rolling
back a foreground route acquisition while it is still starting. Reused route or
display IDs are compared with browser, session, and allocation identity rather
than treated as ownership by themselves. Apply remains the explicit recovery path
for retained state that does not converge automatically. A skipped repair
reports `repaired=false`, preserves quarantine, and returns the typed reason
instead of recommending an unsafe apply.
Use `pnpm test:rdp-guac-cold-restart-readback-live` for the Slice J cold
restart readback gate. It uses the current Guacamole route-pool readiness
report, launches one isolated `remote_headed` browser, checks out one
Guacamole-backed route, restarts the stream/control daemon, and then verifies
the route-pool entry, remote-view route, display allocation, browser, and
Guacamole connection IDs still agree before and after reconcile.
Use `pnpm test:rdp-browser-reattach-until-close-live`,
`pnpm test:rdp-two-route-switching-live`,
`pnpm test:remote-view-reconcile-reattach-live`, and
`pnpm test:dashboard-rdp-reattachable-rail-live` for the P66 RDP
reattachability gates. These live gates require two ready Guacamole route-pool
entries, launch two `remote_headed` browsers with distinct runtime profiles,
prove a browser remains reattachable while its route surface is parked, prove a
second route can be reassigned without closing either browser, check reconcile
keeps parked browsers reattachable, and verify the service-state source for the
dashboard owned-browser rail retains both reattachable RDP browsers. Artifacts
are written under
`/tmp/agent-browser-p66-rdp-reattachment-<mode>-<timestamp>/`.
Use `pnpm test:rdp-guac-route-pool-readiness` before the Slice H many-to-many
gate to inspect the local Guacamole database without printing passwords. It
checks the Guacamole Compose containers, lists redacted RDP connection metadata,
probes the Guacamole web route, checks guacd-to-RDP TCP reachability for the
selected route candidates, requires at least two distinct route candidates by
default, and emits a copyable `AGENT_BROWSER_RDP_ROUTE_POOL_JSON` value when
the provider has enough ready routes. Emitted route-pool entries include
redacted target identity and readiness metadata, not passwords. Pass
`--report-only` to collect the JSON readiness report without failing the
command on a one-route workstation.
Run `pnpm setup:rdp-guac-route-pool -- --dry-run` to review the first static
host-XRDP route-pool bootstrap without changing the host. Run `pnpm
install:privileges -- --dry-run` to review the one-time privileged bootstrap,
then `pnpm install:privileges -- --apply` from an interactive terminal. It
creates the `agent-browser` group, installs the narrow root-owned RDP helper,
banks the reviewed Agent Browser binary by SHA-256 under
`/usr/local/libexec/agent-browser/lease-authority/generations`, initializes the
absent root-private lease authority, and enables its systemd socket. A source
checkout can set `AGENT_BROWSER_LEASE_AUTHORITY_BINARY_SOURCE` to the exact
reviewed release binary. The sudoers rule remains limited to the RDP helper and
does not expose lease signing, state mutation, bootstrap, or upgrade. A healthy
rerun retains the installed authority generation even if another candidate is
present. It can restart an exact stopped socket, but it refuses changed units,
changed banked bytes, or existing invalid authority state. Open a new shell or
run `newgrp agent-browser` after applying it. Then run
`pnpm setup:rdp-guac-route-pool` only after the doctor or display inspector
proves the existing route topology collapsed to one display, or when a
reviewed operator override passes `--force`. It creates or updates every local
XRDP user declared by `AGENT_BROWSER_RDP_ROUTE_USER_POOL_JSON`, creates or
updates the matching Guacamole RDP connections, grants Guacamole
read permission, stores generated XRDP passwords under the user-scoped
Guacamole secret file, restarts XRDP, and then tells you to rerun the
route-pool readiness smoke. The setup command requires the installed
passwordless helper and fails closed when bootstrap is incomplete. It never
falls back to direct interactive sudo and does not print the generated
passwords. The inventory is a JSON array with `id`, `connectionName`, and
`routeUser`; `legacyConnectionName` is optional. When it is absent, the legacy
two-route environment is adapted for compatibility. Route-pool users get an idle Openbox session
that keeps XRDP alive without starting a foreground terminal, so browser-control
routes begin on a terminal-free desktop. This bootstrap only creates distinct
RDP sessions; P03 is complete only after the many-to-many live gate proves
Browser A and Browser B are actually visible through those routes at the same
time.
First run `pnpm status:rdp-guac-postgres`. If the Guacamole Postgres container
uses a durable mount, has no recorded identity discontinuity, and the
initialized database has never contained a schema,
run `pnpm ensure:rdp-guac-postgres -- --apply` to import the Guacamole schema
from the user-scoped init SQL and force a checkpoint before route-pool records
are written. `pnpm setup:rdp-guac-route-pool`,
`pnpm sync:rdp-guac-route-specific-user-pool`, and the legacy autologin setup
run the same guard before mutating Guacamole records, write route records with
`ON_ERROR_STOP`, and force a checkpoint after those route writes. The old
`sync:rdp-guac-existing-user-route-pool` spelling is a compatibility alias to
the route-specific migration because the installed XRDP runtime disproved
same-user color-depth isolation. The guard
refuses to auto-import over a partial `guacamole_*` schema, a stale Docker
Desktop WSL bind attachment, a recorded cluster-identity change, or a wholly
absent schema for a recorded identity. These gates prevent a restart from
silently replacing recoverable database state with a blank schema.
After opening the configured route sessions, run
`pnpm inspect:rdp-route-displays` to map the route users to active XRDP display
names and print the full `AGENT_BROWSER_RDP_ROUTE_POOL_JSON` inventory for the
live gate. The first two legacy display variables remain compatibility output.
Pass `--shell` to
the display inspector or route-pool readiness smoke when you want copyable
`export ...` lines instead of JSON. If the agent user cannot launch onto those
XRDP-owned displays, run `pnpm grant:rdp-route-display-access -- --dry-run` to
review the narrow local X grants, then run
`pnpm grant:rdp-route-display-access -- --apply`. Apply requires the installed
passwordless helper and never falls back to direct sudo as a route user.
When route-specific Linux users and secrets already exist, use
`pnpm sync:rdp-guac-route-specific-user-pool` instead of the sudo setup. It
migrates the exact supported legacy rows in place, configures distinct route
usernames, removes stale color-depth isolation metadata, grants read access,
and leaves unrelated Guacamole rows unchanged. It fails closed on mixed,
duplicate, or ambiguous managed rows. Route readiness prefers live display
allocation inferred from Xorg over persisted display hints.
Use `pnpm test:rdp-guac-many-to-many-live` for the Slice H many-to-many gate.
It prefers the installed `agent-browser` command and, when route variables are
not already set, hydrates `AGENT_BROWSER_RDP_ROUTE_POOL_JSON` and route-display
variables from `agent-browser doctor remote-view --json`. The gate requires at
least two distinct entries and preserves every entry in
`AGENT_BROWSER_RDP_ROUTE_POOL_JSON`. Paired legacy route variables are accepted
through the compatibility adapter. It auto-discovers common local viewer browsers when
`AGENT_BROWSER_RDP_TEST_CLIENT_A_EXECUTABLE` and
`AGENT_BROWSER_RDP_TEST_CLIENT_B_EXECUTABLE` are unset. The harness requires
local embeddable Guacamole frame URLs by default; set
`AGENT_BROWSER_REMOTE_VIEW_URL=http://127.0.0.1:8092/guacamole/` or use
`AGENT_BROWSER_RDP_TEST_ALLOW_PUBLIC_GUAC_URL=1` only for a reviewed public
ingress diagnostic.
Route entries may include `target.displayName` in
`AGENT_BROWSER_RDP_ROUTE_POOL_JSON`; paired display variables remain a legacy
two-route input handled by the compatibility adapter.
When display targets are present, the smoke launches each browser directly on
that route's XRDP display with `displayIsolation="shared_display"` and requires
the two display names to be distinct. When display targets are absent, it uses
the service private-display allocator.
The smoke launches two `remote_headed` browsers, checks out distinct
routes, creates two observer leases per route, assigns Viewer 1 as controller
for Browser A and Viewer 2 as controller for Browser B, opens the tiled
workspace view in both dashboard clients, refreshes Browser A's tile, closes
Browser A, and proves Browser B remains ready. It crops each dashboard iframe
from the tile screenshots and runs OCR against the remote-view pixels so the
gate proves route A shows Browser A and route B shows Browser B, not only that
two iframe URLs loaded. It saves service state, viewer/controller lease proof,
tile screenshots, target-binding crops and OCR text, provider route evidence,
and close/release artifacts under
`/tmp/agent-browser-rdp-guac-many-to-many-<timestamp>/`.
When a browser row, Guacamole route, and CDP tab appear to disagree, run
`pnpm audit:route-handoff -- --json` before mutating state. The read-only audit
joins active browsers, tabs, display allocations, remote-view routes,
route-pool entries, viewer leases, runtime convergence, stream URLs, and
retained visible-window proof. It classifies each row as route-bound ready,
route-bound proof missing, route-bound terminal only, direct remote-headed,
foreign CDP, or stale/retained so route confusion can be attached to incident
notes without storing cookies, screenshots, or page contents.

You can also manage streaming at runtime with `stream enable`, `stream disable`, and `stream status`:

```bash
agent-browser stream enable --port 9223   # Re-enable on a specific port
agent-browser stream disable              # Stop streaming for the session
```

The WebSocket server streams the browser viewport and accepts input events.
Service-owned non-remote browsers with a reachable CDP endpoint advertise a
`cdp_screencast` entry in `viewStreams`. The dashboard can embed that loopback
stream from browser rows or tab details, and it queues `view_focus` before
opening a tab-specific stream. When CDP, browser health, or the stream server
is unavailable, the same record reports `readiness.state="unavailable"` with a
compact reason instead of exposing a dead open button.

### Service Status

Service failures retain the legacy `error` string and may also return a
versioned `failure` object. Clients should branch on
`failure.retryDisposition`, never on error prose. In particular,
`service_state_lock_timeout` with `effectState: "effect_uncertain"` means the
browser action may have completed before terminal job persistence failed. Read
the returned job and trace locators before retrying. For
`runtime_lifecycle_existing_owner_requires_explicit_transition`, refresh the
access plan and reuse a browser only when that current plan supplies both the
exact `browserId` and `sessionName`. Neither condition permits a blind retry or
a duplicate profile lane.

Exclusive Service State writers publish a bounded holder sidecar beside the
selected state file while they own the cross-process file lock. A file-lock
timeout appends a validated holder status, PID plus process-start identity,
build generation, operation, mode, phase, monotonic wait and elapsed-hold
timing, acquisition wall time, and available coarse state counts when that
evidence is current;
missing, stale, corrupt, or racy evidence is reported as unknown or stale.
The sidecar contains no URLs, profile paths, page data, credentials, or request
payloads and is removed by the exact holder before normal lock release. This
diagnostic never grants retry, cleanup, takeover, or force-unlock authority.

Retirement keeps an exclusive retirement fence and shared Service State
admission during external effects. Diagnostic snapshots remain readable;
controller publication and handoff writes remain fenced. A blocked writer
returns within its lock budget with `agent-browser service jobs --json` as a
read-only inspection command. Inspect the job and current access plan before
retrying; an uncertain effect must be reconciled rather than replayed. The
holder identifies `holder_lock_scope=retirement_fence` separately from the
shared state lock. Current elapsed hold uses a fresh same-boot monotonic clock
on Unix; legacy holders and unsupported clocks report `unknown`, never their
last frozen sample. Build generation is reported as recorded, independently
of an installed executable's path.

Service mutations prepare their candidate and serialized transaction
outside exclusive ownership, then revision-fence the short commit interval. A
single stale candidate may be replayed by the repository against a fresh
snapshot. That is an internal state-transaction retry only: browser, tab,
route, provider, and tenant effects remain outside the replayable closure and
are never retried by this mechanism. Unknown top-level fields are preserved.

On Linux, opening the normal Service repository upgrades legacy JSON automatically.
The original file is retained at `~/.agent-browser/service/state.json.sqlite-cutover`.
The former `state.json` path becomes a directory containing `service.sqlite3`.
The filesystem must support atomic exchange of a file and a directory. If the
upgrade stops after fencing old writers, keep both paths and the transaction
journal intact. Correct the storage problem and reopen with the same or a
newer compatible binary. Never replace the directory with the old file.

A verified copy can recover individual tab and event records. Damage to
registration, policy, or ownership evidence can still block requests. Other
platforms retain the JSON store and cannot open an upgraded Linux installation.

If a Service request fails before dispatch because Service State is unavailable,
read the recovery details from the CLI, MCP or HTTP response. On the owning
workstation run the following command under the same user account.

```bash
agent-browser service recover --json
```

Check `obstacle`, `backup`, `priorEffects` and `nextAction`. Historical profiles
can help identify a registration. They cannot prove current access, occupancy
or the outcome of an earlier request. If inspection recommends staging,
run `agent-browser service recover --restore --json`. The copy must match independent
commit evidence or a verified retained source. Check `candidate` and
`restoreBlocked` before continuing. Staging preserves the damaged store and
does not activate the candidate. Resolve ambiguous accounts and prior effects
with their owners. Resume through the normal authorized profile workflow
only after checking current authority and occupancy.

A readable SQLite file can still contain damaged Service records. Check
`backupCurrentness` separately from copy integrity. A verified copy with
unknown currentness can omit later changes. When
`configurationContinuation` reports `exact_committed_rows_reconstructible`,
Service can reconstruct the missing configuration against the committed
record digest. Check the profile and current lease before starting a new
authorized request. If verification fails, keep the original evidence and
follow `nextAction`. An unknown `backup.throughRevision` leaves the upper end of
the uncertainty interval open.

Validate an explicitly selected Service State file with the installed
candidate before using those bytes as runtime state:

```bash
agent-browser service state validate --path /tmp/candidate-state.json --json
```

The path must be absolute. The command uses the same bounded-stack parser and
cross-record invariant checker as the durable store and returns
`stateSha256`, `parserIdentitySha256`, `accepted`, and an `accepted` or
`error` classification. The parser identity is the SHA-256 of the running
`agent-browser` executable. Validation never starts a service and never
consults, locks, recovers, or writes the default Service State store.

Service State save errors can report a transaction outcome. `outcome=aborted`
means rollback succeeded. With `outcome=uncertain`, recovery may still publish
the change. With `outcome=committed`, publication succeeded but journal cleanup
failed. If recovery prevented a new save from starting, the outcome belongs
to the prior transaction. These labels describe the state files only.
A browser action may already have run even if rollback succeeded.

Preserve the journal. Run the diagnostic command printed with the error,
`agent-browser service state validate --path <absolute-path> --json`.
It checks only the primary file and can report a missing or damaged file
without replaying the journal. Resolve the storage failure before loading
Service State again. Verify the original request and its effects before
continuing. A successful validation alone cannot confirm the operation.

Current `service status` responses include
`serviceStateLockDiagnostics`, a bounded process-local view of active lock
holders, recent waits and holds, timeout counters, and recovered process-lock
poisoning. Use it to distinguish current contention from a completed timeout.
It is diagnostic only, contains no profile paths or request payloads, and is
never persisted into Service State.

Use `service status` to inspect the service-mode control plane and configured service entities without launching a browser. `service runtime-backup status` verifies the current Browser Runtime SQLite backup without changing it. `service runtime-backup create` performs one online backup, validates its SQLite integrity and digest, and retains at most one previous backup. These backup commands never restore data and do not modify the separate Service State store.

Only the runtime host upgrades an older Browser Runtime database to schema 10. It verifies a separate backup of the database and control files before converting records. If a client reports that migration is required, arrange an authorized host upgrade. Reconnect MCP with the current executable afterward. Preserve the upgraded store and its action receipts. Restoring an older backup could repeat a completed action.

Use a schema 10 reader with the upgraded database and its backups.
An older MCP client may report `browser_runtime_database_schema_unsupported:10`
before reaching the host. Restart that client with the current executable and reconnect.

Activity reservations prevent automatic retirement
through command execution and session publication. Unknown effects retain their
veto and original readback obligation; acknowledgement alone does not release it.
Positive original-process exit permits resource recovery while preserving the
unknown command record. Unavailable observation retains the veto; recovery does
not replay the original command or adopt a replacement process as its evidence.

CDP-free idle closure binds OS termination to the original PID, process start
identity and executable, then confirms exit without a debugging connection or
force-kill fallback. An explicit human handoff can supersede unfinished idle
cleanup after excluding its worker and freshly verifying that the original
browser is still alive. Agent Browser retains the attempted-close history and
its unsettled outcome, publishes unchanged task identity and completes the
original Native reservation before restoring access. Handoff focus renews the
existing task activity clock; ordinary retention continues to apply.
A valid retained CDP-free handoff can recover a conclusively ended browser through
existing Native recovery. Settled automatic closure and ordinary exit keep their
respective proof requirements. Recovery preserves the logical task, tab, links
and profile and asks Chrome to restore its saved session instead of opening the
initial startup URL. Fresh launches still use that configured URL. CDP-free startup suppresses Chrome's first-run and default-browser prompts so they do not replace the intended page. Unsaved
in-memory page state cannot be reconstructed. Missing absence proof, unsettled
close operations and changed targets remain refused; recovery never resets the
profile or replays CDP navigation. During mode replacement, Native readiness is
checked against the observed replacement launch assignment before atomic
publication, including when placement changes its desktop. Window visibility
qualification uses observation only and does not wait for input-policy readiness.
An acknowledged handoff-link deletion also wins a concurrent lifetime edit;
stale publication cannot restore that link.

Acknowledged command activity is removed only with an atomic publication receipt.
The latest 4096 receipts allow bookkeeping retries after a lost reply without
replaying browser actions. Unknown or expired IDs and changed physical browser
identities remain rejected. Idle-publication errors distinguish `unavailable`,
`invalid_record`, `activity_active` and `conflict` using the
`browser_session_idle_publication_` prefix. Preserve the original action record;
these errors do not authorize replay, profile reset or clearing activity state.

The automatic-close candidate persists its exact operation before preparing
native viewer exclusion, records each close attempt before the physical effect,
and publishes session state with retirement custody before completing the fence.
A lost completion reply is reconciled against the original fence after restart.
Unresolved physical close outcomes retain custody; native workflow and installed
acceptance remain pending.

Pending retirement custody also fences changes to its browser, tab and session
projection inside SQLite publication and launch/recovery admission transactions.
Unrelated profiles can continue. `browser_session_publication_idle_retirement_fenced`
means that publication would overwrite an unresolved original operation; it does
not authorize another close or replacement launch.

A physical close requires a fresh atomic attempt admission. A stale coordinator
reads the original pending attempt instead of treating an idempotent record
update as permission to close again. When one command expires old work and
reopens its profile, the host publishes and completes the old retirement before
reusing its logical browser identity.

Preparation attempts also require fresh atomic admission. After interruption,
the owner reads the exact original fence. A known prepared operation with no
admitted close can publish unchanged task state before completing that fence;
a delayed actor then cannot admit its old effect. An absent fence after an
unknown prepare remains unresolved.

Before delegating a browser command, the candidate checks durable profile custody.
An unresolved retirement returns `browser_session_idle_readback_required` before
tab acquisition, creation, navigation, focus or command execution. Process-liveness
observation remains available. Atomic admission against a retirement starting
concurrently with a new command remains pending source qualification.

After sending a close to a reattached browser, Agent Browser checks for up to
five seconds that the original process exited. A missing process or a different
verified start identity at the same PID confirms exit, even if the reply was lost.
If observation remains unavailable, the service returns
`browser_session_process_observation_unavailable` with an unresolved outcome.

The launch-custody candidate retains kernel start identity captured with the
original launched child or verified profile attachment. Restart reads the stored
identity; a reused PID or missing-identity replay cannot replace it. Older records
remain explicitly without that evidence. Recording the first kernel identity
promotes the private database reader version atomically. A new retirement scope
freezes the published launch identity, and SQLite validates that exact join in
its claim transaction. Restart preserves the frozen evidence. Admitted automatic
effects and readback use that scope. A changed kernel start proves the original
ended without attaching or closing its replacement. Live-target readback queries
only the verified original browser and frozen target. New automatic groups with
missing legacy evidence defer before any new claim, native preparation or attempt.
Existing unresolved operations retain original readback obligations; a scoped
runtime request without identity returns `browser_session_idle_original_identity_missing`
and cannot adopt the current PID. Native workflow and installed qualification
remain pending.

```bash
agent-browser service status
agent-browser service status --watch --interval 1000
agent-browser service status --full-tab-history
agent-browser service watch --interval 1000 --count 5
agent-browser service reconcile
agent-browser service runtime-backup status
agent-browser service runtime-backup create
agent-browser service resources
agent-browser service gc --dry-run
agent-browser service gc --apply --review-token <token>
agent-browser service prune-retained
agent-browser service prune-retained --orphaned-profiles
agent-browser service prune-retained --display-allocations
agent-browser service prune-retained --apply
agent-browser service access-plan --service-name CanvaCLI --agent-name codex --task-name openCanvaWorkspace --login-id canva
agent-browser service profiles
agent-browser service leases
agent-browser service sessions
agent-browser service browsers
agent-browser service tabs
agent-browser service monitors
agent-browser service monitors --summary --failed
agent-browser service monitors --state faulted
agent-browser service monitors run-due
agent-browser service monitors pause google-login-freshness
agent-browser service monitors resume google-login-freshness
agent-browser service monitors reset google-login-freshness
agent-browser service monitors triage google-login-freshness --by operator --note reviewed
agent-browser service site-policies
agent-browser service providers
agent-browser service challenges
agent-browser service cancel <job-id> --reason stale
agent-browser service retry browser-1 --by operator --note approved
agent-browser service acknowledge browser-1 --by operator --note triaged
agent-browser service resolve browser-1 --by operator --note recovered
agent-browser service activity browser-1
agent-browser service trace --service-name JournalDownloader --task-name probeACSwebsite
agent-browser service jobs --limit 20
agent-browser service jobs --id <job-id>
agent-browser service jobs --state failed --action navigate --since 2026-04-22T00:00:00Z
agent-browser service jobs --service-name JournalDownloader --task-name probeACSwebsite
agent-browser service incidents --limit 20
agent-browser service incidents --summary --state active --handling-state unacknowledged
agent-browser service incidents --remedies
agent-browser service remedies
agent-browser service remedies apply --escalation monitor_attention --by operator --note reviewed
agent-browser service remedies apply --escalation browser_degraded --by operator --note reviewed
agent-browser service remedies apply --escalation os_degraded_possible --by operator --note host-inspected
agent-browser service incidents --id browser-1
agent-browser service incidents --handling-state unacknowledged
agent-browser service incidents --severity critical --escalation os_degraded_possible
agent-browser service incidents --state active --kind service_job_timeout
agent-browser service incidents --state recovered --handling-state resolved --browser-id browser-1
agent-browser service incidents --service-name JournalDownloader --task-name probeACSwebsite
agent-browser service events --limit 20
agent-browser service events --kind browser_health_changed --browser-id browser-1 --since 2026-04-22T00:00:00Z
agent-browser service events --service-name JournalDownloader --task-name probeACSwebsite
agent-browser service events --kind browser_recovery_started
agent-browser service events --kind browser_recovery_override
agent-browser service events --kind profile_lease_wait_started
agent-browser service events --kind tab_lifecycle_changed
```

The response includes worker state, browser health, queue depth, profile lease wait pressure, persisted records from the selected Service repository, configured service-mode profiles, sessions, monitors, site policies, providers from `agent-browser.json` and `~/.agent-browser/config.json`, and a no-launch `launchConfig` diagnostic for the configured browser build and executable path. `launchConfig.profileSmoke` reports whether `pnpm test:wsl-windows-chromium-profile-live` is applicable for the current WSL Windows `chromium-stealthcdp` posture. In text mode, it summarizes profiles, the derived `profileAllocations` view, browsers, sessions, and profile lease wait pressure with service, agent, task, profile, profile selection reason, profile lease disposition, lease conflicts, lease, last lease observation timestamp, cleanup, browser linkage, health, and retained observation fields. `profileAllocations` is also returned by `service profiles`, `GET /api/service/profiles`, `GET /api/service/status`, and `agent-browser://profiles`; use `GET /api/service/profiles/<profile-id>/allocation` or `getServiceProfileAllocation()` when a software client needs one allocation row. Profile collections include `profileSources`, and profile lookup plus access-plan responses include `selectedProfileSource`, so clients can tell whether the effective profile came from config, runtime observation, or persisted state. The allocation view lists holder sessions, exclusive holders, waiting profile-lease jobs, conflict session IDs, related service, agent, and task labels, linked browsers, compact browser health summaries, linked tabs, the current lease state, and the recommended next action for each known profile. It refreshes the control-plane snapshot in the selected Service repository but does not launch a browser. It also probes persisted browser records: dead local PIDs are marked `process_exited`, unreachable CDP endpoints with a live PID are marked `cdp_disconnected`, unreachable CDP endpoints without a PID are marked `unreachable`, and endpoints that answer health probes but fail target-list discovery are marked `degraded`. Reachable CDP endpoints are queried for live page and webview targets, updating `tabs` and known session/tab relationships in service state. Non-ready browsers close their known tabs during reconciliation so stale tab state does not look active. When reconciliation removes stale session/tab ownership links, it appends a `reconciliation` event with `details.action: "session_tab_ownership_repaired"` and the removed relationships. Configured profiles, sessions, monitors, site policies, and providers override entries with the same IDs from the persisted state. Browser launch, close, and command-time stale-browser detection update the persisted browser health records for the active session. Browser records retain the latest non-ready health evidence in `lastHealthObservation`, so service status clients can inspect failure metadata without reconstructing events. Use `service profiles`, `service sessions`, `service browsers`, `service tabs`, `service monitors`, `service site-policies`, `service providers`, and `service challenges` for focused collection views without parsing the full status payload. Active monitor records are checked by the daemon scheduler when due; use `service monitors run-due`, `POST /api/service/monitors/run-due`, `browser_discover` administration metadata for `service_monitors_run_due`, or `runDueServiceMonitors()` to check due active monitors immediately. The response includes per-monitor results, including stale profile IDs for profile-readiness probes. Use monitor pause/resume commands or helpers to change only the retained monitor state while preserving health evidence. Checks update `lastCheckedAt`, `lastSucceededAt`, `lastFailedAt`, `lastResult`, and `consecutiveFailures`, and failed probes set the monitor `state` to `faulted` and append a service incident event. A `profile_readiness` monitor target checks retained no-launch readiness for a target login identity; expired fresh rows are marked stale and removed from `authenticatedServiceIds` without launching Chrome. Unexpected process-exit health and recovery events include `details.processExitCause: "unexpected_process_exit"` and `details.failureClass: "browser_process_exited"`; active local Chrome exits also include `processExitDetection`, `processExitPid`, exit code or signal when available, and `browserStderrLogPath` when Chrome stderr was captured under `~/.agent-browser/tmp/chrome-launches/`. Browser launch events include `browserStderrLogPath` when Chrome stderr capture is available. CDP-disconnect health events also include `browserStderrLogPath` when agent-browser owns the local Chrome process. During close, agent-browser first tries a polite browser shutdown and then force kills owned browser processes if needed; close-generated health events include `details.shutdownReasonKind: "operator_requested_close"`, `details.processExitCause: "operator_requested_close"`, and shutdown outcome flags. Polite shutdown failure leaves the browser record `degraded`, and force-kill failure leaves it `faulted` with an OS-degraded warning. When a queued command finds the active browser process exited or the CDP connection disconnected, agent-browser records that failure before cleanup and relaunch. Runtime profile and custom profile launches also populate linked service profile and session records, including `serviceName`, `agentName`, `taskName`, `profileSelectionReason`, `profileLeaseDisposition`, `profileLeaseConflictSessionIds`, and `lastLeaseObservedAt` when the caller provides enough context. Service-scoped launches reject active exclusive profile conflicts by default before starting another browser; set `profileLeasePolicy: "wait"` and `profileLeaseWaitTimeoutMs` to wait for release instead. Same-session retained browser reuse remains allowed.

`service leases` exposes first-class profile lease authority without launching a browser. HTTP `GET /api/service/profile-leases`, MCP `agent-browser://profile-leases`, and generated helpers `getServiceProfileLeases()` and `findServiceProfileLease()` return the same collection. Use `service leases watch` or `watchServiceProfileLeases()` for bounded or abortable polling. Each record names the authenticated principal, exact owner generation, subordinate session and tab work, blocking identity axes, authorized actions, typed continuity recourse, and doctor findings. A current canonical profile claim is the sole operational projection for that profile: retained sessions and owner bindings remain visible context but cannot add doctor blockers. It reports `state=active` with `recourse=continue_with_active_claim`; the claim does not by itself prove that a browser process exists. Use `service leases doctor`, `service leases <id> inspect`, or `service leases <id> explain` for focused diagnosis. Register a service principal with `service leases register --principal-id <id> --profile-id <id> --capability-out <absolute-private-path>`. Registration can happen before or after first launch. Rejoin, renew, and release require the exact current `--revision` and read the capability from `--capability-file`; the raw capability is never accepted on the command line or retained in Service State. When a pre-registered capability later has one exact uncontested ready owner session, or registration finds one live session blocked by `unproven_session_authority`, the lease authorizes `rejoin`. Run `service leases <id> rejoin --revision <revision> --capability-file <path> --expires-at <rfc3339>`. Rejoin may establish the missing binding or compare-and-swap the same principal, profile, and capability binding to a newer current ready owner generation, then binds only that unique exact session and its same-browser active tabs. After an unexpected browser exit, a non-expired registered session work lease preserves this exact profile selection while replay creates the next owner generation. Labels, expired work, and legacy observations cannot cross that gap. Ambiguous sessions, mismatched browsers, and foreign principals fail closed. HTTP mutations require an `Authorization: Bearer` header, while MCP mutation tools accept the ephemeral `profileCapability` field. `service leases <id> reconcile plan` and `planServiceProfileLeaseReconciliation()` return a sealed, expiring descriptor bound to the current boot epoch. When only the same registered capability's owner generation is stale and the exact ready profile, browser, process, and session route still agree, the plan contains one `refresh_principal_owner_binding` transition even when no subordinate session work remains. Apply rechecks every bound identity before advancing that binding and fails closed if the evidence or boot epoch changed. Legacy retained evidence remains observation-only and caller labels cannot grant profile authority. Rows backed only by released or expired legacy sessions report `state=historical`, expose read actions only, have no blocking identity axes, and do not make lease doctor unhealthy. Current nonterminal legacy session or owner evidence still requires identity reconciliation only when no canonical claim exists. Observation-only current lease rows advertise `profile_acquire` when the capability-bound acquisition coordinator is the executable recourse. The dashboard maps `reconcile_plan` to its no-effect Reconcile plan action and offers Acquire profile for `profile_acquire`; it does not reinterpret observation-only evidence as lease mutation authority.

A current registered capability with a resolved profile identity and no retained owner, browser, session or tab work is `registered_idle`, with `acquire_profile` recourse and no missing-owner-binding finding. This is an observation-only registration, not an active claim. Acquisition still authenticates the capability and checks current ownership. No owner binding, capability rotation or browser launch is performed by diagnostics.

Reconciliation also seals a single `rejoin_owned_browser` transition when the current lease explicitly authorizes `rejoin`. It reuses the direct rejoin checks for one exact uncontested ready owner and binds only that session and its same-browser active tabs, through the plan expiry. Apply rechecks current capability, lease revision, owner, process, routes, boot epoch and custody before mutation. A missing owner binding therefore has a supported plan/apply repair when rejoin is already permitted; ambiguous or foreign work remains blocked. Lease doctor findings concern profile-owner authority, while ordinary tab permission is evaluated separately. Profiles already represented by a canonical claim or registered-capability lease do not also produce a legacy owner row; a genuine missing-binding finding remains on the capability lease.

If a registered private capability file is lost, inspect only its public authority with `service leases capability-status --principal-id <id> --profile-id <id>`. Rotation is available only when exactly one active grant exists and the profile has no canonical claim or subordinate work. Copy the returned `capabilityId` and `registryRevision` into `service leases rotate-capability --principal-id <id> --profile-id <id> --expected-capability-id <id> --expected-registry-revision <n> --capability-out <absolute-private-path>`. The compare-and-swap mutation revokes only that exact grant, writes one new user-private `0600` file, and rebinds only the same current owner identity when present. It never recovers or prints the old raw capability, accepts a secret on argv, or rotates through HTTP or MCP.

Canonical release authenticates the profile capability and exact current claim inside one serialized mutation. It advances the resource fence, removes only that claim, and returns an idempotent `canonicalTerminalReceipt`. Unrelated authority mutations do not create a false release conflict, and replay returns the original terminal result without treating retained history as a current lease.

A strict claim may advertise `recover_plan`, but the legacy CLI, HTTP, MCP, generated-client, and dashboard recovery plan/apply adapters currently fail closed with `lease_authority_protected_recovery_surface_required`. A recovery bearer cannot be retained in Service State. These public operations become executable only after principal registration, resource registration, claim acquisition, planning, and apply all route through the protected authority service.

`service recovery acquire --profile-id <id> --capability-file <path>` is the high-level capability-bound profile acquisition entry point. It never accepts a client-selected daemon route. On Linux, the protected root authority enrolls the exact profile path, authenticates the capability, derives a fresh principal-owned route, acquires one broker-managed ephemeral claim, and consumes one in-process browser-launch permit. Retained Service State sessions, owners, transitions, and warnings are observational only and cannot select the route or deny the launch. HTTP uses `POST /api/service/profiles/acquire`, MCP uses `service_profile_acquire`, and generated clients use `acquireServiceProfile()`.

An acquired Linux response contains `leaseAuthority.kind=protected` with the current claim and committed process-backed owner. It never returns an executable authorization. Browser launch and owner registration complete through the protected authority before the response is emitted. If completion fails, Agent Browser closes the launched browser and records the consumed intent as uncertain before any retry. A confirmed close reconciles the exact owner ID and generation. A failed or unproven shutdown retains that owner for later reconciliation. Non-Linux builds retain the compatibility acquisition path until the protected authority service is ported.

The JSON response from `service browsers` includes `protectedBrowserOwnerObservations` keyed by browser ID for protected launches and adoptions. Each entry is linked through `authorityReceiptId`, carries exact owner and process axes, has a bounded freshness interval, and always reports `operationalAuthority: false`. It is a candidate locator for inspection only. Adoption, cleanup, transfer, or denial must revalidate reservation, holder, physical occupancy, and effect-channel custody through the protected root authority.

Structurally valid historical protected-owner observations remain readable even
when their browser row has ended or been removed. They do not create a browser
record or grant current authority. Invalid structure, forged authority and
inconsistent live PID bindings still return
`protected_browser_owner_observation_invalid`.

Opening a profile can finish its original retirement transaction when the close
is already settled and its logical scope has ended. Agent Browser requires exact
Native fence readback and atomic publication before completing that fence; it
never repeats the physical close. This reconciliation is limited to the requested
profile. Unresolved effects, changed identities and unavailable Native proof
retain their original reconciliation requirement.

On Linux, effect-channel custody is derived from the established loopback TCP connections to the exact observed CDP listener and the user-owned processes holding those socket inodes. A vanished executor with no remaining holder is absent, while inherited, additional, or unresolved holders remain uncertain. Adoption rechecks that the selected candidate is the sole holder before committing the new owner generation.

An expired prepared or uncertain adoption cannot remain an operational blocker after the exact listener has no effect-channel holder. The next serialized prepare terminalizes it as aborted and may admit a fresh idempotency key. Aborted and superseded terminal receipts are compactable history; only a receipt backing the current owner remains protected from operational compaction.

Trust material is stored as immutable generations under
`~/.agent-browser/service/lease-authority-trust/generations/`. The private
`lease-authority-signing-key.v3.json` and public
`lease-authority-verification-keyring.v2.json` become current together through
`selected-generation.v1.json` only after both files and their digest manifest
are durable. Effect and recovery verification load only the selected public
keyring, never create missing authority, and reject mixed generations,
digest changes, symlinks, non-files, foreign ownership, or group and world
access. A pre-generation key file requires explicit migration and cannot cause
a parallel trust root to be silently bootstrapped. If the selected public verifier survives private-key loss,
issuance returns `lease_authority_signing_key_recovery_required` and never
silently creates a replacement signer behind the existing trust root. File
permissions alone are not the final production custody boundary. Plan 0144
still requires an independently supervised signer identity before installation.

`service recovery plan` creates a zero-effect, expiring recovery plan for explicit review. Apply with `service recovery apply --plan-file <path> --capability-file <path> --session-name <sealed-daemon-route>`. The daemon rechecks the plan seal, Service State revision, owner generation, process and lock evidence, then retries acquisition once and stores a durable receipt. Read it with `service recovery status <recovery-id> --capability-file <path>`.

Profile access uses a filesystem-like policy. New and ambiguous legacy profiles default to `shared-local`, where a stable self-declared `clientSubjectId` is sufficient and legacy ambiguity is a nonblocking access advisory. When no durable profile is selected and site policy does not require one, the broker assigns that client a deterministic disposable `managed-ephemeral-*` profile and returns an executable launch request. Later labeled requests recover the same self-declared subject and may continue a consistent shared-local session without constructing strict runtime-owner proof. `restricted` requires authenticated ingress and `exclusive` requires a registered profile capability. Use `service_profile_policy_mutate` with `profileId`, `expectedRevision`, and either `mode` plus the `administrator`, `participant`, or `observer` preset, or an exact `targetPolicy`. Narrowing an occupied profile first fences new admission. The caller choosing narrower access must clear incompatible users before the policy commits. Successfully closed tabs remain as history and no longer block the drain; disconnected or otherwise nonterminal tabs still count. Forced cleanup is separate: `service_profile_tab_evict` accepts only an exact `authorizationId` and `tabId` from a persisted eviction plan. Software clients can use `createServiceProfilePolicyMutationRequest()`, `requestServiceProfilePolicyMutation()`, `createServiceProfileTabEvictionRequest()`, and `requestServiceProfileTabEviction()`.

Service client tab helpers carry target routing from the handle, but never borrow its owner subject or identity assurance. Supply the current caller labels or explicit identity on each request.

A cold shared-local plan supplies a stable `shared-profile-*` logical session derived from the admitted subject and profile. Copy that planned request so execution never inherits unrelated identity from the runtime host's ambient lane.

A registered profile that needs interactive sign-in can use queued service request action `service_profile_manual_seeding_acquire` with `profileId` and `targetServiceId`. It opens one route-bound headed browser without CDP and returns only an opaque `/remote-view/<handoff-id>` operator handoff. Replays reuse the same live process and handoff. After the operator finishes, call `service_profile_manual_seeding_close` with the exact returned `profileId`, `targetServiceId`, `handoffId`, and `pid`. Close verifies and stops that process, releases only its route, and returns the separate attachable relaunch and authentication-probe next actions. Visibility is never authentication evidence.

Use `service_browser_contamination_report` for a no-effect inventory of inert and review-required retained browser rows. An eligible inert row can be removed only through `service_browser_retirement_plan` followed by `service_browser_retirement_apply` with the unchanged, unexpired plan. Planning returns the affected browser identity, record revision, evidence digest, reasons, and expiry. Apply compare-and-swaps those fields and returns a durable terminal receipt. Retirement never substitutes for `service_browser_close` and never terminates a process. The dashboard keeps incident handling separate from selected-browser retirement, previews the redacted plan, and requires an `AlertDialog` confirmation before apply.

An explicit `service_browser_close` requests terminal shutdown even after retained-browser recovery. Service callers require the profile full_shutdown permission, and the service verifies current lifecycle ownership before closing. Ordinary retained-connection teardown continues to preserve the browser. Terminal close succeeds only after exact process exit and physical profile lock release are proven; incomplete proof retains the cleanup obligation and refuses success.

`service status` also returns `crashRegenerationTransactions`, a redacted view of replayable recovery progress. It includes stable principal, profile, browser, route, connection, route-user, and durable-handoff identities plus the current phase, readiness, and safe recourse. Host PIDs, socket identities, display numbers, viewer-session IDs, and provider generations remain private Service State evidence.

The Service dashboard projects this collection into each profile allocation. It shows principal provenance, lease revision, owner generation, identity blockers, doctor findings, recourse, and current authorized actions. Rejoin, renew, release, and reconciliation controls require the private capability in an ephemeral password field. The dashboard never stores that capability in browser storage or Service State. Reconciliation planning is read-only, and apply stays disabled unless the sealed plan is explicitly effect-capable.

Ordinary status projects at most 50 unreferenced closed-tab rows while retaining
all live, transitional, crashed, session-referenced, handle-bearing, challenge,
snapshot, and screenshot rows. `closedTabProjection` reports the mode, cap,
total, retained, omitted, and deterministic ordering. Use
`service status --full-tab-history` or
`GET /api/service/status?full-tab-history=true` for the complete response-only
diagnostic projection. Status projection never deletes or rewrites persisted
service state, so routing and stale-handle classification remain authoritative.

The dashboard requests
`GET /api/service/status?projection=dashboard-summary`. This additive HTTP-only
projection caps growth-prone collections, preserves current identity and
actionability fields, reports omitted counts and focused detail routes, and
fails closed above its declared 2 MiB response ceiling. The ordinary CLI, MCP,
client, and HTTP status surfaces remain complete. Do not use the dashboard
summary as proof that omitted historical records do not exist.

Current Service Status responses also include additive `runtimeLifecycle`
readback across CLI JSON, HTTP `GET /api/service/status`, typed MCP
`service_status`, the generated client's `getServiceStatus()` and
`createServiceStatusMcpToolCall()` helpers, Service State, and the dashboard. It combines the shared
runtime multiplicity report, lifecycle-owner and cleanup-obligation counts,
reconciliation freshness, protected and reclaimable resource pressure, profile
and generation retention effects, and the current blocking incident. Normal
steady state is one dashboard process, one runtime host, no legacy per-session
daemon, and one selected executable generation. A hot upgrade may temporarily
report a transaction-bound `convergence_window`; any unbound overlap is drift.
Automatic GC applies only to exact package-owned unattended classes. Persistent
profiles, review-gated candidates, and ambiguous resources remain protected.

With `profileLeasePolicy: "wait"`, the control-plane scheduler keeps the blocked request queued while it polls for profile release, so the worker can continue dispatching unrelated service requests.

Software clients can call `summarizeServiceProfileAllocationBrowserHealth()` on `getServiceProfileAllocation()` or any `profileAllocations` row to produce the same compact browser-health labels shown by `service profiles`. If the client already has an access-plan response, `getServiceProfileAllocationForAccessPlan()` fetches the broker-selected profile allocation without manually unpacking `selectedProfile.id`. The summary helper returns `compact`, `compactLabels`, ready and non-ready browser IDs, health states, and an inspection recommendation for logs, traces, and operator-facing status output.

Run `pnpm test:service-site-policy-sources-no-launch` to validate that HTTP `GET /api/service/site-policies`, MCP `agent-browser://site-policies`, and `getServiceSitePolicies()` report config, persisted-state, and built-in site-policy source metadata without launching Chrome. Run `pnpm test:service-collections-live` to validate that CLI, HTTP, and MCP expose matching service-owned profile, session, browser, tab, monitor, site-policy, provider, and challenge collections for one live runtime-profile session.

The persisted service state includes a `reconciliation` snapshot with `lastReconciledAt`, `browserCount`, `changedBrowsers`, and `lastError` so operators can confirm when browser-health probes last ran.

The persisted service state also includes bounded audit records for recent control-plane jobs in `jobs`, a derived `incidents` collection that groups retained incident signals by browser or service scope, plus an `events` log with reconciliation summaries, browser health transitions, browser recovery starts, profile lease wait transitions, ownership-repair details, and tab lifecycle changes such as discovered tabs, URL or title changes, and closed tabs. Job records track request action, priority, timestamps, final success or failure, requested remote-headed `displayIsolation`, and error text without storing large command payloads.

Use `service reconcile` to run the persisted browser health and target probes intentionally without requesting a control-plane status snapshot. This command updates the same `reconciliation` snapshot, expires due or orphaned session leases without launching a browser, returns `expiredSessionLeases`, `expiredSessionLeaseCount`, `remoteViewRepair`, and `routePoolRefresh`, refreshes live tab records for reachable browser CDP endpoints, and appends service events. It also completes an owned closing runtime lifecycle only when the exact owner generation still matches, the recorded process group is absent, the registered profile path matches the lifecycle identity, and the profile lock is absent. Live, locked, unmatched, and ambiguous lanes remain unchanged. A later managed launch may replace that exact `terminal/satisfied` owner under a new logical browser ID only by advancing one generation with no pending transfer or lifecycle-key collision; the lifecycle record moves to the new ID and retains one cleanup obligation. The local runtime interlock passes the readiness-verified pool through `--authoritative-route-pool-json <json-array>` so stable route entries track current Guacamole connection and display assignments after a reboot. A conflicting active allocation is retained and reported in `skippedActiveConflictEntryIds` instead of being redirected.

Reconciliation removes a legacy degraded, profile-less late-close browser row only when its exact owner generation proves terminal process exit and profile-lock release, cleanup is satisfied, and no operational session, tab, process identity, or presentation remains. It preserves the close failure in a `terminal_degraded_placeholder_removed` reconciliation event and retains the lifecycle evidence. Missing or conflicting proof keeps the row for inspection.

Use `service resources` or HTTP `GET /api/service/resources` to inspect the
read-only resource monitor summary without launching a browser. The response
includes `runtimeLanes` plus managed-lane and cleanup-obligation counts. A
`bootEpoch` value identifies the current host boot, and
`bootEpochFindings` reports prior, missing, or unavailable epochs with
`rediscover_current_evidence` recourse. Findings never authorize effects or
cleanup. Browser, session-lease, display, viewer, runtime-lifecycle, PID, and
selected-socket observations capture the epoch that authenticated them; stable
profile, logical browser, route, connection, route-user, and durable handoff
IDs survive reboot. A package-launched or managed-attached Chrome lane is registered with canonical
profile, exact process, CDP endpoint, owner-generation, and target-set evidence
before it is projected ready. Ownership transfer, retained detach, recovery,
and owned close move the same cleanup obligation; terminal close requires exact
process exit and profile-lock release.
Uncorrelated display processes remain protected: missing Service State records
do not prove package ownership, so foreign displays are neither cleanup
candidates nor readiness-impacting stale resources. Use
`service gc --dry-run` to receive a short-lived review token for conservative
cleanup candidates, then use `service gc --apply --review-token <token>` only
after reviewing that dry-run. A named or persistent profile remains protected
from data deletion, but its exact lifecycle-owned `closing` process tree can be
reclaimed without deleting the profile. Apply mode fences the root PID, start
token, executable, process group, owner generation, launch identity, and profile
identity before signaling the full process group. It sends SIGTERM first, uses
SIGKILL only for a still-matching tree, removes only the stale `SingletonLock`
after the full group exits, and appends compact service-event counts. The Service dashboard shows
candidate count and estimated candidate RSS but does not expose one-click
destructive cleanup. Resource warnings include
`duplicate_live_browsers_for_profile` and `duplicate_active_profile_leases`
when retained state shows avoidable duplicate pressure for one profile; install
doctor reports those as `service_duplicate_profile_pressure`.

Resource policy can be tuned with bounded environment variables. `AGENT_BROWSER_RESOURCE_INACTIVITY_MIN_SECONDS` controls abandoned-lane eligibility and defaults to 300 seconds, with accepted values from 60 through 86400. The remaining variables are warning thresholds only: `AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_RSS_BYTES` defaults to 4294967296 with a 67108864 through 68719476736 range; `AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_DESCENDANTS` defaults to 64 with a 1 through 4096 range; `AGENT_BROWSER_RESOURCE_PER_BROWSER_MAX_TABS` defaults to 128 with a 1 through 16384 range; `AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_LANES` defaults to 16 with a 1 through 4096 range; `AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_PROCESSES` defaults to 256 with a 1 through 65536 range; and `AGENT_BROWSER_RESOURCE_WORKSTATION_MAX_RSS_BYTES` defaults to 68719476736 with a 67108864 through 1099511627776 range. Threshold findings do not authorize cleanup. Every retirement still requires a reviewed candidate or explicit force override plus fresh exact identity, ownership, inactivity, and process-tree revalidation.

To install the optional read-only resource monitor timer, run
`AGENT_BROWSER_BIN=$(pwd)/cli/target/debug/agent-browser bash scripts/install-resource-monitor-user-timer.sh`
after building the intended binary. The timer writes an aggregate-only summary
to `~/.agent-browser/service/resource-monitor-summary.json`; read it with
`agent-browser service resources --monitor-summary`. Remove the timer with
`bash scripts/remove-resource-monitor-user-timer.sh`. The timer never applies
cleanup.

Use `service prune-retained` when the retained service inventory has accumulated closed tabs or inert browser records after many operator and agent sessions. It is dry-run by default and removes nothing unless `--apply` is present. The default candidate set is closed tabs plus `not_started` browser records that have no PID, CDP endpoint, active sessions, view streams, or non-closed tabs. Add `--process-exited-browsers` only after reviewing failure evidence, because `process_exited` and `unreachable` records may still explain a crash, shutdown, or host problem. With `--abandoned-sessions`, that explicit flag can also remove old failed retained session lanes that have no retained tabs. Add `--orphaned-profiles` for unreferenced ephemeral profile records and directories. Present managed one-time directories require 24 terminal hours with no process or retained reference. Failed or quarantined profiles require seven days and review. Persistent profiles are never age-deleted. Apply moves an eligible directory through an exact-root quarantine manifest, reports projected and reclaimed bytes, and removes its Service State record only after filesystem reclamation succeeds. Add `--display-allocations` to classify retained display allocation records and include only apply-safe orphan, stale-route, or historical-placeholder allocations in the prune candidates.

Add `--released-sessions` when released or expired session records should be pruned with their inert linked `not_started` browser placeholders. The session must have no retained tabs and every linked browser must have no PID, CDP endpoint, view streams, profile binding, or non-self active sessions. Add `--abandoned-sessions` only after operator review; it applies the same inert-placeholder rule to shared or exclusive session leases that would otherwise continue to affect profile allocation. When `--process-exited-browsers` is also present, abandoned-session cleanup can prune old linked `process_exited` or `unreachable` browser records that have no retained tabs, even when stale failure or view-stream metadata is still attached. Abandoned shared or exclusive sessions must also have a parseable `lastLeaseObservedAt` or `createdAt` older than `--abandoned-session-min-age-minutes`, which defaults to `1440`. Dry-runs report skipped abandoned sessions as `abandonedSessionsMissingAgeTimestamp` or `abandonedSessionsTooFresh` so operators can distinguish unsafe stale-looking placeholders from actual prune candidates. The `skippedSummary` field reports the top skipped groups by stable prefix after trimming trailing numeric run suffixes, including total and omitted group counts, and text output shows the same top groups for triage.

Use `service repair-retained` before abandoned-session cleanup when legacy inert session placeholders lack parseable age evidence. It is dry-run by default and only mutates state with `--apply`. The default repair stamps the current observation time into `lastLeaseObservedAt` for shared or exclusive sessions that have no retained tabs and only inert self-linked `not_started` browser placeholders. Repaired sessions become too fresh for `--abandoned-sessions` pruning until the minimum age guard elapses, which prevents a repair from immediately turning into deletion.

`service status` includes `retainedDisplayAllocations`, a classification summary that separates retained historical display-allocation rows from live browser, session, tab, and route-pool readiness. Use its `cleanupCommand` value for the dry-run before applying display allocation compaction.

The Service dashboard shows a retained-state cleanup workflow when persisted state grows large. It queues `service_prune_retained` and `service_repair_retained` through `POST /api/service/request`, runs dry-runs first, includes orphaned custom and managed one-time profile candidates in the reviewed prune result, and only enables apply after the operator has a reviewed candidate result in view.

Browser row remedies also use `POST /api/service/request`. `service_browser_close` politely closes the active service browser identified by `params.browserId` and records the same shutdown health used by CLI close. `service_browser_repair` makes one degraded or faulted retained browser record retryable again after operator review. Dashboard row buttons enable these actions only when `GET /api/service/contracts` advertises support and the selected browser state matches the action.

Use `service access-plan` before browser work when an operator, agent, or software client needs the same no-launch broker recommendation as HTTP `GET /api/service/access-plan` and MCP `service_access_plan`. Pass `--session-name <lane>` to select an existing service session or the exact `replacementSessionName` advertised for a cleanup-satisfied terminal owner. The plan expands a unique live-session mapping into both `browserId` and `sessionName`; a missing, ambiguous, incompatible, or non-authorized replacement mapping makes `decision.serviceRequest.available` false instead of falling back to `session:default` or launching an unrelated replacement. Text output includes the selected profile, manual-seeding posture, monitor freshness recommendation, service request availability, and compact `browser_build_summary` explaining which browser build won. Access-plan JSON also includes `decision.profileReuse`, which reports whether the selected profile should reuse an existing compatible live browser, wait for the profile lease with `profileLeasePolicy: "wait"`, or launch a new browser because no compatible acquisition lane exists. A healthy retained browser linked only to inactive sessions reports `rejoin_profile_lease` with blocker `expired_session_recovery_required`; inspect and rejoin the exact profile lease, then request a fresh access plan. `compatibleLiveBrowserCount` counts browsers that can accept the planned operation, while `sameProfileLiveBrowserCount` reports the broader healthy same-profile observation. When the recommendation is `reuse_existing_browser`, the copied `decision.serviceRequest.request` includes top-level `browserId` and `sessionName` route hints so HTTP `POST /api/service/request`, MCP `service_request`, and generated client helpers route ordinary tab and browser commands to the existing daemon lane instead of the service daemon. For `supersede_terminal_owner`, the copied request includes the exact terminal-owner replacement session route. Nonterminal lifecycle and owner rows remain diagnostic evidence. They do not block a cold launch or supply a session identity without a canonical current claim or fresh exact physical collision. Duplicate live browsers or duplicate active leases for the selected profile are surfaced as `duplicatePressure` so clients can queue instead of cloning equivalent runtime profiles. Dashboard launcher eligibility rows use the same `decision.profileReuse` advisory as the row reason when access-plan data has been fetched.

Principal-bound profile reuse requires the profile capability. HTTP callers pass it only as `Authorization: Bearer <profile-capability>` to both `GET /api/service/access-plan` and `POST /api/service/request`. MCP callers pass the ephemeral `profileCapability` field to `service_access_plan` and `service_request`. Generated clients pass `profileCapability` as an option and convert it to the bearer header. Caller labels such as `serviceName` and `agentName` remain attribution only and never grant authority. An authenticated matching principal can reuse its exact retained browser and session. On its first tab request, the broker supplies a stable principal-owned daemon session derived from the public principal and profile identities, prepares that route before relay, and avoids inheriting an unrelated transport default session or its profile lease. Before relay, the broker also attaches an internal route authorization receipt to authenticated cold and terminal-replacement launches. The daemon revalidates the exact capability identity, profile, route, owner generation when present, and absence of competing live authority, so a request reported as available cannot be rejected merely because its prelaunch session record exists before the runtime owner is registered. Capability rotation does not change that route, and raw capability material is never used in its name. A capability bound to one profile cannot cold-launch or reuse a different profile, even when the requested profile has no retained session or lease. When a canonical active claim exists, `decision.profileReuse` reports its claim id, revision, fencing token, and principal id. The matching principal may continue, an unauthenticated caller gets `authenticate_for_profile_reuse`, and a foreign principal gets `wait_for_foreign_principal` even when no session projection exists. Contradictory identity evidence gets `lifecycle_profile_identity_inconsistent`. Capabilities must never appear in URLs, request bodies, command-line arguments, logs, or persisted Service State.

For shared runtime profiles, `decision.profileReuse.sharedAcquisition` is the
structured client contract. It reports the sharing policy, acquisition mode,
route hint fields, retained `browserId` and `sessionName` when reuse is
available, queue serialization, cleanup expectation, and whether duplicate
process launch is allowed. The default authenticated-profile policy is
`exclusive_process` plus `shared_browser_tabs`, so clients should open an
attributed service-owned tab in the retained browser instead of launching a
second Chrome process on the same profile directory.

Use `service status --watch` or `service watch` for a polling operator view of worker health, browser health, queue depth, profile lease wait pressure, and reconciliation status. In JSON mode, each poll is emitted as one JSON response line.

Use `service cancel <job-id>` to mark a queued or lease-waiting service job cancelled before it dispatches or request cooperative cancellation for a running job. Running cancellation drops the active service future, records the job as `cancelled`, and cleans up browser state before the worker accepts more work. Terminal jobs are rejected rather than rewritten. Add `--reason <text>` to record an operator-readable reason for queued cancellation.

Use `service acknowledge <incident-id>` to mark a retained incident seen by an operator. Add `--by <text>` to record who acknowledged it and `--note <text>` to persist a short operator note.

Use `service resolve <incident-id>` to mark a retained incident handled. This preserves the derived incident record while adding durable resolution metadata. Add `--by <text>` to record who resolved it and `--note <text>` to persist a resolution note.

Acknowledgement and resolution also append retained service events with `incident_acknowledged` and `incident_resolved` kinds. Incident detail includes those handling events alongside the health and job events that define the grouped incident. Use `service activity <incident-id>` to fetch a normalized chronological timeline for one retained incident without reconstructing it client-side.

The activity response is the canonical agent-facing incident timeline. It returns `{ incident, activity, count }`. Each activity item includes `id`, `source`, `timestamp`, `kind`, `title`, and `message`, plus `eventId` or `jobId` when it came from a retained event or job. Event and job items include trace context fields such as `browserId`, `profileId`, `sessionId`, `serviceName`, `agentName`, and `taskName` when known, so clients can display one timeline without rejoining raw records. Older retained incidents can include `source: "metadata"` acknowledgement or resolution items when handling metadata predates retained handling events.

Use `service trace --service-name <name> --task-name <name>` to inspect related events, jobs, incidents, and normalized activity in one response. Add `--limit <n>`, `--browser-id <id>`, `--profile-id <id>`, `--session-id <id>`, `--agent-name <name>`, or `--since <timestamp>` to narrow a trace view for one service, agent, task, browser, profile, session, or time window. This is the preferred service debugging surface when a client needs a complete timeline without issuing separate jobs, incidents, events, and incident activity requests. The response includes a `summary` object with compact service, agent, task, browser, profile, and session context rows plus per-context record counts, target identity hints, control-plane modes, lifecycle-only job counts, naming warnings for missing service, agent, or task labels, and `summary.contexts[].attention` intervention metadata when incidents or missing labels need follow-up. Attention metadata is UI-neutral and uses `presentation: "client_decides"` so clients choose whether to log, prompt, show a dashboard affordance, or raise another operator channel. `summary.contexts[].targetServiceIds` lists the normalized target-service, site, and login identity hints observed on retained jobs in that context; text output shows them as `targets=...`. `summary.contexts[].controlPlaneModes` lists modes such as `cdp`, `cdp_free`, and `service`, and `lifecycleOnlyJobCount` counts retained jobs such as CDP-free launches that manage browser or profile lifecycle without a CDP-backed tab. `summary.browserCapabilityLaunches` lists compact launch binding decision rows from retained launch events or matching service sessions, including applied or skipped state, reason, browser build, binding ID, host ID, executable ID, and context labels. Text output includes a `Browser capability launches` block when those decisions are present, and the dashboard trace explorer renders the same rows as operator cards. `summary.displayAllocations` aggregates requested private, shared, and ambient display allocation across retained jobs in the trace, and each context also reports its observed `displayAllocations` plus `unrecordedDisplayAllocationJobCount`; software clients can call `summarizeServiceTraceDisplayAllocations()` to consume the same rollup without copying dashboard grouping logic. In the dashboard, display-allocation summary cards jump to the Jobs workspace with the matching display filter applied. `summary.profileLeaseWaits` provides a per-job profile lease wait rollup with outcome, timing, conflict sessions, and trace labels. Text output includes a `Profile lease waits` block when that summary or the raw wait events are present. In the dashboard, profile lease wait cards and job-backed timeline rows jump to the Jobs workspace with the retained job id filter applied, incident-backed timeline rows jump to the Incidents workspace with the retained incident id filter applied, and incident detail actions derive trace filters from retained incident context before loading the broader trace in Events. The dashboard also renders copyable CLI and HTTP handoff strings for the active trace filters so an operator can paste the same query into another agent, terminal, or software client. Browser crash recovery traces expose the canonical sequence in `events`: a `browser_health_changed` event with `currentHealth` such as `process_exited` or `cdp_disconnected` and `details.currentReasonKind`, then `browser_recovery_started` with `details.reasonKind`, `details.reason`, `details.attempt`, `details.retryBudget`, `details.nextRetryDelayMs`, and `details.policySource`, then a `browser_health_changed` event with `currentHealth: "ready"` after relaunch. Stale health and recovery events also include `details.failureClass`, such as `browser_process_exited`, `cdp_unresponsive`, `cdp_endpoint_unreachable`, or `target_discovery_failed`. Process-exit health and recovery events also include `details.processExitCause: "unexpected_process_exit"`. Active local Chrome process exits include `details.processExitDetection: "local_child_try_wait"`, `details.processExitPid`, `details.processExitCode` or `details.processExitSignal` when available, and `details.browserStderrLogPath` when Chrome stderr was captured under `~/.agent-browser/tmp/chrome-launches/`. Browser launch events include `details.browserStderrLogPath` when Chrome stderr capture is available. CDP-disconnect health events also include `details.browserStderrLogPath` when agent-browser owns the local Chrome process. `details.policySource` reports `default`, `config`, `env`, or `cli` for the retry budget, base backoff, and max backoff values. Operator-requested shutdown health events instead include `details.shutdownReasonKind: "operator_requested_close"` and `details.processExitCause: "operator_requested_close"` plus polite-close and force-kill outcome flags, so clients can separate clean or degraded closes from unexpected exits. If the next attempt would exceed the default retry budget, the browser is marked `faulted` and the command fails instead of relaunching. HTTP clients read the same payload from `/api/service/trace`, and MCP clients read it through the `service_trace` tool.

Use `service retry <browser-id> --by <operator> --note <text>` to explicitly allow one new recovery attempt for a faulted browser. It records a `browser_recovery_override` event, moves the browser back to a retryable stale health state, and resets retry counting from that override boundary. HTTP retry requests accept `service-name`, `agent-name`, and `task-name` query parameters, and MCP `service_browser_retry` accepts `serviceName`, `agentName`, and `taskName`, so override events appear in filtered service traces.

Use `service jobs --limit <n>` to inspect recent control-plane jobs without parsing the full service state. Use `service jobs --id <job-id>` to inspect one retained job directly. Add `--state <state>`, `--action <action>`, `--profile-id <id>`, `--session-id <id>`, `--service-name <name>`, `--agent-name <name>`, `--task-name <name>`, or `--since <timestamp>` to filter jobs before the limit is applied. Valid states are `queued`, `waiting_profile_lease`, `running`, `succeeded`, `failed`, `cancelled`, and `timed_out`. `--since` accepts RFC 3339 timestamps. Jobs include `namingWarnings` when a request is missing `serviceName`, `agentName`, or `taskName`; these warnings are advisory and do not reject anonymous compatibility requests. Jobs also retain target identity hints: singular `targetServiceId`, `siteId`, and `loginId` preserve the exact singular request fields when present, and `targetServiceIds` contains the normalized target-service, site, and login identity set used for profile selection. `controlPlaneMode` is `cdp`, `cdp_free`, or `service`, and `lifecycleOnly` is true for CDP-free launches and service lifecycle jobs that do not represent a CDP-backed tab interaction. Current warning values are `missing_service_name`, `missing_agent_name`, and `missing_task_name`. `hasNamingWarning` is `true` when `namingWarnings` is non-empty. `pnpm test:service-health-live` includes the static API/MCP parity guard, HTTP job-naming check, and service-request live smoke; run `pnpm test:service-api-mcp-parity`, `pnpm test:service-job-naming-live`, or `pnpm test:service-request-live` directly when only one contract needs validation.

Use `service incidents --limit <n>` to inspect grouped retained incidents directly without parsing the full service state. Add `--summary` to group the current filtered incident set by escalation, severity, and state with each group's recommended next action. Add `--remedies`, or use `service remedies`, for the compact operator ladder that returns active `browser_degraded`, `monitor_attention`, and `os_degraded_possible` groups only. Use `service remedies apply --escalation monitor_attention`, HTTP `POST /api/service/remedies/apply?escalation=monitor_attention`, MCP `service_remedies_apply`, or `applyServiceRemedies()` to acknowledge all active monitor-attention incidents and reset the reviewed monitor failure counters through the service worker. Use `service remedies apply --escalation browser_degraded` after operator review to batch retry enablement for active degraded-browser incidents. Use `service remedies apply --escalation os_degraded_possible` only after host inspection to batch the existing faulted-browser retry remedy for active OS-degraded-possible incidents. HTTP clients can request the same ladder with `summary=true&remedies=true`, and MCP clients can pass `summary: true` and `remediesOnly: true` to `service_incidents`. Run `pnpm test:service-remedies-cli-no-launch` and `pnpm test:service-remedies-json-no-launch` to validate CLI text plus JSON ladders. Run `pnpm test:service-remedies-apply-json-no-launch` to validate monitor-attention, degraded-browser, and OS-degraded batch apply JSON plus persisted state changes without launching Chrome. Run `pnpm test:service-incident-summary-http` plus `pnpm test:service-incident-summary-mcp` to validate both summary paths and their shared filter matrix without launching Chrome. Use `service incidents --id <incident-id>` to fetch one retained incident together with its expanded related events and jobs. Incident detail also includes acknowledgement and resolution metadata when present. Incidents include `severity`, `escalation`, `recommendedAction`, and monitor metadata when a failed service monitor created the incident, so CLI, HTTP, MCP, and dashboard clients do not infer operator priority differently. Failed service monitors use `monitor_attention`, expose `monitorId`, `monitorTarget`, and `monitorResult` on the incident. Summary groups include `browserIds`, `monitorIds`, `monitorResetCommands`, and `remedyApplyCommand` so operators and agents can see the exact affected browsers and the batch apply command. Add `--state <state>`, `--severity <severity>`, `--escalation <escalation>`, `--handling-state <state>`, `--kind <kind>`, `--browser-id <id>`, `--profile-id <id>`, `--session-id <id>`, `--service-name <name>`, `--agent-name <name>`, `--task-name <name>`, or `--since <timestamp>` to filter incidents before the limit is applied. Trace-context filters match related events and jobs. Valid incident states are `active`, `recovered`, and `service`. Valid severities are `info`, `warning`, `error`, and `critical`. Valid escalations are `none`, `browser_degraded`, `browser_recovery`, `job_attention`, `monitor_attention`, `service_triage`, and `os_degraded_possible`. Valid handling states are `unacknowledged`, `acknowledged`, and `resolved`. Valid kinds are `browser_health_changed`, `reconciliation_error`, `service_job_timeout`, and `service_job_cancelled`. `--since` compares the incident `latestTimestamp` using RFC 3339 timestamps.

Use `service events --limit <n>` to inspect recent reconciliation summaries, browser launch metadata, browser health transitions, browser recovery starts, browser recovery overrides, profile lease wait and lifecycle transitions, tab lifecycle changes, and incident handling events without parsing the full service state. Launch, health, recovery, and profile lease events include `profileId`, `sessionId`, `serviceName`, `agentName`, and `taskName` when that context is known. Add `--kind <kind>`, `--browser-id <id>`, `--profile-id <id>`, `--session-id <id>`, `--service-name <name>`, `--agent-name <name>`, `--task-name <name>`, or `--since <timestamp>` to filter events before the limit is applied. Valid kinds are `reconciliation`, `browser_launch_recorded`, `browser_health_changed`, `browser_recovery_started`, `browser_recovery_override`, `tab_lifecycle_changed`, `profile_lease_wait_started`, `profile_lease_wait_ended`, `profile_lease_lifecycle_changed`, `reconciliation_error`, `incident_acknowledged`, and `incident_resolved`. Profile lease wait events include `details.jobId`, `details.outcome`, `details.conflictSessionIds`, retry timing, and waited timing when known. Profile lease lifecycle events identify registration, rejoin, renewal, or release without retaining the raw capability. `--since` accepts RFC 3339 timestamps.

When the session stream server is running, agents can read the same service surface over HTTP without shelling out:

```bash
curl "http://127.0.0.1:<stream-port>/api/browser/url"
curl "http://127.0.0.1:<stream-port>/api/browser/title"
curl "http://127.0.0.1:<stream-port>/api/browser/tabs?verbose=true"
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/navigate" -H "content-type: application/json" -d '{"url":"https://example.com","waitUntil":"load"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/back" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/forward" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/reload" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/new-tab" -H "content-type: application/json" -d '{"url":"https://example.com/next"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/switch-tab" -H "content-type: application/json" -d '{"index":0}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/close-tab" -H "content-type: application/json" -d '{"index":1}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/viewport" -H "content-type: application/json" -d '{"width":1280,"height":720,"deviceScaleFactor":1}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/user-agent" -H "content-type: application/json" -d '{"userAgent":"AgentBrowserClient/1.0"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/media" -H "content-type: application/json" -d '{"colorScheme":"dark","reducedMotion":"reduce"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/timezone" -H "content-type: application/json" -d '{"timezoneId":"America/Chicago"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/locale" -H "content-type: application/json" -d '{"locale":"en-US"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/geolocation" -H "content-type: application/json" -d '{"latitude":41.8781,"longitude":-87.6298,"accuracy":10}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/permissions" -H "content-type: application/json" -d '{"permissions":["geolocation"]}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/cookies/get" -H "content-type: application/json" -d '{"urls":["https://example.com"]}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/cookies/set" -H "content-type: application/json" -d '{"name":"session","value":"abc","url":"https://example.com"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/cookies/clear" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/storage/get" -H "content-type: application/json" -d '{"type":"local","key":"token"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/storage/set" -H "content-type: application/json" -d '{"type":"local","key":"token","value":"abc"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/storage/clear" -H "content-type: application/json" -d '{"type":"local"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/console" -H "content-type: application/json" -d '{"clear":false}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/errors" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/set-content" -H "content-type: application/json" -d '{"html":"<main>Ready</main>"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/headers" -H "content-type: application/json" -d '{"headers":{"X-Client":"agent-browser"}}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/offline" -H "content-type: application/json" -d '{"offline":false}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/dialog" -H "content-type: application/json" -d '{"response":"status"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/clipboard" -H "content-type: application/json" -d '{"operation":"write","text":"copied text"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/upload" -H "content-type: application/json" -d '{"selector":"#file","files":["/tmp/file.txt"]}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/download" -H "content-type: application/json" -d '{"selector":"#download","path":"/tmp/download.txt"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/wait-for-download" -H "content-type: application/json" -d '{"path":"/tmp/download.txt","timeoutMs":5000}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/pdf" -H "content-type: application/json" -d '{"path":"/tmp/page.pdf"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/response-body" -H "content-type: application/json" -d '{"url":"/api/data","timeoutMs":5000}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/har/start" -H "content-type: application/json" -d '{}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/har/stop" -H "content-type: application/json" -d '{"path":"/tmp/capture.har"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/route" -H "content-type: application/json" -d '{"url":"**/api/*","response":{"status":200,"body":"{}","contentType":"application/json"}}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/unroute" -H "content-type: application/json" -d '{"url":"**/api/*"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/requests" -H "content-type: application/json" -d '{"filter":"/api","method":"GET","status":"2xx"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/request-detail" -H "content-type: application/json" -d '{"requestId":"<request-id>"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/snapshot" -H "content-type: application/json" -d '{"selector":"main","interactive":true}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/screenshot" -H "content-type: application/json" -d '{"selector":"main","path":"page.png"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/click" -H "content-type: application/json" -d '{"selector":"#submit","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/fill" -H "content-type: application/json" -d '{"selector":"#query","value":"search text","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/wait" -H "content-type: application/json" -d '{"selector":"#result","text":"Ready","timeoutMs":5000}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/type" -H "content-type: application/json" -d '{"selector":"#query","text":" more","delayMs":10}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/press" -H "content-type: application/json" -d '{"key":"Enter"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/hover" -H "content-type: application/json" -d '{"selector":"#menu"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/select" -H "content-type: application/json" -d '{"selector":"#state","values":["CA"]}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-text" -H "content-type: application/json" -d '{"selector":"#result"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-value" -H "content-type: application/json" -d '{"selector":"#query"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/is-visible" -H "content-type: application/json" -d '{"selector":"#result"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-attribute" -H "content-type: application/json" -d '{"selector":"a","attribute":"href"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-html" -H "content-type: application/json" -d '{"selector":"main"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-styles" -H "content-type: application/json" -d '{"selector":"#result","properties":["display","width"]}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/count" -H "content-type: application/json" -d '{"selector":".row"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/get-box" -H "content-type: application/json" -d '{"selector":"#result"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/is-enabled" -H "content-type: application/json" -d '{"selector":"#submit"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/is-checked" -H "content-type: application/json" -d '{"selector":"#remember"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/check" -H "content-type: application/json" -d '{"selector":"#remember"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/uncheck" -H "content-type: application/json" -d '{"selector":"#remember"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/scroll" -H "content-type: application/json" -d '{"direction":"down","amount":500}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/scroll-into-view" -H "content-type: application/json" -d '{"selector":"#footer"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/focus" -H "content-type: application/json" -d '{"selector":"#query"}'
curl -X POST "http://127.0.0.1:<stream-port>/api/browser/clear" -H "content-type: application/json" -d '{"selector":"#query"}'
curl "http://127.0.0.1:<stream-port>/api/service/status"
curl "http://127.0.0.1:<stream-port>/api/service/profiles"
curl "http://127.0.0.1:<stream-port>/api/service/profiles/lookup?service-name=JournalDownloader&login-id=acs"
curl "http://127.0.0.1:<stream-port>/api/service/profiles/journal-downloader/allocation"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/profiles/journal-downloader" -H "content-type: application/json" -d '{"name":"Journal Downloader","allocation":"per_service","keyring":"basic_password_store","persistent":true,"targetServiceIds":["acs"],"authenticatedServiceIds":["acs"],"sharedServiceIds":["JournalDownloader"]}'
curl -X DELETE "http://127.0.0.1:<stream-port>/api/service/profiles/journal-downloader"
curl "http://127.0.0.1:<stream-port>/api/service/sessions"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/sessions/journal-run" -H "content-type: application/json" -d '{"serviceName":"JournalDownloader","agentName":"codex","taskName":"probeACSwebsite","profileId":"journal-downloader","lease":"exclusive","cleanup":"close_browser"}'
curl -X DELETE "http://127.0.0.1:<stream-port>/api/service/sessions/journal-run"
curl "http://127.0.0.1:<stream-port>/api/service/browsers"
curl "http://127.0.0.1:<stream-port>/api/service/tabs"
curl "http://127.0.0.1:<stream-port>/api/service/site-policies"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/site-policies/google" -H "content-type: application/json" -d '{"originPattern":"https://accounts.google.com","interactionProfile":"headed","challengeStrategy":"avoid"}'
curl -X DELETE "http://127.0.0.1:<stream-port>/api/service/site-policies/google"
curl "http://127.0.0.1:<stream-port>/api/service/providers"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/providers/manual" -H "content-type: application/json" -d '{"name":"Manual approval","kind":"manual_approval","enabled":true}'
curl -X DELETE "http://127.0.0.1:<stream-port>/api/service/providers/manual"
curl "http://127.0.0.1:<stream-port>/api/service/challenges"
curl "http://127.0.0.1:<stream-port>/api/service/trace?service-name=JournalDownloader&task-name=probeACSwebsite"
curl "http://127.0.0.1:<stream-port>/api/service/jobs?limit=20&state=failed"
curl "http://127.0.0.1:<stream-port>/api/service/jobs/<job-id>"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/jobs/<job-id>/cancel"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/browsers/<browser-id>/retry?by=operator&note=approved&service-name=JournalDownloader&task-name=probeACSwebsite"
curl "http://127.0.0.1:<stream-port>/api/service/incidents?summary=true&limit=20&handling-state=unacknowledged"
curl "http://127.0.0.1:<stream-port>/api/service/incidents?summary=true&remedies=true"
curl "http://127.0.0.1:<stream-port>/api/service/incidents/<incident-id>"
curl "http://127.0.0.1:<stream-port>/api/service/incidents/<incident-id>/activity"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/incidents/<incident-id>/acknowledge?by=operator&note=triaged"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/incidents/<incident-id>/resolve?by=operator&note=recovered"
curl "http://127.0.0.1:<stream-port>/api/service/events?limit=20&kind=browser_health_changed"
curl "http://127.0.0.1:<stream-port>/api/service/contracts"
curl "http://127.0.0.1:<stream-port>/api/service/access-plan?service-name=JournalDownloader&login-id=acs&site-policy-id=acs"
curl "http://127.0.0.1:<stream-port>/api/service/monitors"
curl "http://127.0.0.1:<stream-port>/api/service/monitors?summary=true&failed=true"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/monitors/google-login-freshness" -H "content-type: application/json" -d '{"name":"Google login freshness","target":{"site_policy":"google"},"intervalMs":60000,"state":"paused"}'
curl -X DELETE "http://127.0.0.1:<stream-port>/api/service/monitors/google-login-freshness"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/request" -H "content-type: application/json" -d '{"serviceName":"JournalDownloader","agentName":"article-probe-agent","taskName":"probeACSwebsite","siteId":"acs","action":"navigate","params":{"url":"https://example.com","waitUntil":"load"}}'
curl -X POST "http://127.0.0.1:<stream-port>/api/service/request" -H "content-type: application/json" -d '{"serviceName":"agent-browser-dashboard","agentName":"operator","taskName":"workspace-viewport-takeover","action":"view_takeover","params":{"browserId":"session:rdp-hardening-a","sessionName":"rdp-hardening-a","streamId":"remote-headed-view","provider":"rdp_gateway","openMode":"iframe"}}'
curl -X POST "http://127.0.0.1:<stream-port>/api/service/remedies/apply?escalation=monitor_attention&by=operator&note=reviewed"
curl -X POST "http://127.0.0.1:<stream-port>/api/service/reconcile"
```

The HTTP API loads the same persisted and configured service state as the CLI before relaying state-changing requests to the daemon. Named browser endpoints are thin wrappers over the same daemon command queue as `/api/command` and MCP tools. POST bodies accept the same command fields as the underlying action, including `serviceName`, `agentName`, `taskName`, and `jobTimeoutMs` for traceable software clients. `GET /api/service/contracts` and MCP `agent-browser://contracts` return compatibility metadata for service request schema IDs, contract versions, routes, MCP tool names, and supported actions. `GET /api/service/contracts` also advertises `serviceBrowserCapabilityRegistryResponse`, `serviceBrowserCapabilityRegistryUpsertResponse`, `serviceBrowserCapabilityPreflightResponse`, `serviceProfileAllocationResponse`, `serviceProfileReadinessResponse`, `serviceProfileSeedingHandoffResponse`, `serviceProfileLookupResponse`, `serviceAccessPlanResponse`, `serviceDisplayAllocationsResponse`, `serviceRemoteViewRoutesResponse`, `serviceRoutePoolResponse`, and `serviceViewerLeasesResponse`; the metadata names the `@agent-browser/client/service-observability` helpers and the lookup selection order software clients should expect. `GET /api/service/browser-capability-registry` and MCP `agent-browser://browser-capability-registry` follow `docs/dev/contracts/service-browser-capability-registry.v1.schema.json` and return the advisory no-launch browser host, executable, capability, profile compatibility, preference binding, and validation evidence registry. `POST /api/service/browser-capability-registry/<collection>/<id>`, MCP `service_browser_capability_registry_upsert`, `upsertServiceBrowserCapabilityRegistryRecord()`, and `upsertServiceBrowserPreferenceBinding()` follow `docs/dev/contracts/service-browser-capability-registry-upsert-response.v1.schema.json` and add or replace one advisory registry record through the same service worker queue. `GET /api/service/browser-capability/preflight`, MCP `service_browser_capability_preflight`, and `getServiceBrowserCapabilityPreflight()` follow `docs/dev/contracts/service-browser-capability-preflight-response.v1.schema.json` and run the same browser capability launch gates without starting Chrome against effective configured and persisted service state. Manifest-resolved default executables do not block this preflight as explicit overrides; caller-supplied executable paths still do. `POST /api/service/request` accepts one intent object with `serviceName`, `agentName`, `taskName`, `siteId`, `loginId`, `accountId`, `url`, target-service hints, explicit `profile` or `runtimeProfile` hints, `action`, `params`, and `jobTimeoutMs`, then queues that browser action through the same service-owned control path. Its request object follows `docs/dev/contracts/service-request.v1.schema.json`; the MCP `tools/call` wrapper follows `docs/dev/contracts/service-request-mcp-tool-call.v1.schema.json`. `GET /api/service/jobs` and `GET /api/service/jobs/<id>` return service job records matching the repo schema at `docs/dev/contracts/service-job-record.v1.schema.json`; retained jobs include requested `displayIsolation`, requested and resolved `displayAllocationId`, requested and resolved `remoteViewRouteId`, `routePoolEntryId`, `viewerLeaseId`, and `controllerLeaseId` for remote-headed route audit. Their response envelopes follow `docs/dev/contracts/service-jobs-response.v1.schema.json`. `GET /api/service/incidents` and `GET /api/service/incidents/<id>` return service incident records matching the repo schema at `docs/dev/contracts/service-incident-record.v1.schema.json`; their response envelopes follow `docs/dev/contracts/service-incidents-response.v1.schema.json`. `GET /api/service/events` returns service event records matching the repo schema at `docs/dev/contracts/service-event-record.v1.schema.json`; its response envelope follows `docs/dev/contracts/service-events-response.v1.schema.json`. HTTP and MCP profile, browser, session, tab, monitor, site policy, provider, challenge, display allocation, remote-view route, route pool, and viewer lease records follow the matching repo schemas under `docs/dev/contracts/service-*-record.v1.schema.json`; profile records include derived `targetReadiness` rows. Service status and compact collection response envelopes follow the matching status and collection response schemas under `docs/dev/contracts/`. `GET /api/service/display-allocations`, `GET /api/service/remote-view-routes`, `GET /api/service/route-pool`, and `GET /api/service/viewer-leases` return no-launch remote-view route state. Software clients can use `getServiceDisplayAllocations()`, `getServiceRemoteViewRoutes()`, `getServiceRoutePool()`, `getServiceViewerLeases()`, `findServiceDisplayAllocation()`, `findServiceRemoteViewRoute()`, and `findServiceViewerLease()` instead of parsing Guacamole URLs. `GET /api/service/profiles/<id>/allocation` follows `docs/dev/contracts/service-profile-allocation-response.v1.schema.json` and returns one derived profile allocation row, including the same `targetReadiness` rows. `GET /api/service/profiles/<id>/readiness` and MCP `agent-browser://profiles/{profile_id}/readiness` follow `docs/dev/contracts/service-profile-readiness-response.v1.schema.json` and return one profile's no-launch readiness rows without allocation details. `GET /api/service/profiles/<id>/seeding-handoff` and MCP `agent-browser://profiles/{profile_id}/seeding-handoff{?targetServiceId,siteId,loginId}` follow `docs/dev/contracts/service-profile-seeding-handoff-response.v1.schema.json` and return the exact detached `runtime login` command, setup URL, operator steps, warnings, and persisted lifecycle record derived from `targetReadiness`; `POST /api/service/profiles/<id>/seeding-handoff` and MCP `service_profile_seeding_handoff_update` update that lifecycle through the serialized service-state mutator; pass `targetServiceId`, `siteId`, or `loginId` when a profile has multiple target identities. `GET /api/service/profiles/lookup` follows `docs/dev/contracts/service-profile-lookup-response.v1.schema.json` and applies the authoritative service profile selector for `serviceName` plus target, site, login, account, or URL identity. `GET /api/service/access-plan` follows `docs/dev/contracts/service-access-plan-response.v1.schema.json` and returns the service-owned no-launch recommendation that combines the selected profile, readiness, readiness summary, site policy, enabled providers, retained challenges, and decision fields before a caller requests browser control. `GET /api/service/monitors` follows `docs/dev/contracts/service-monitors-response.v1.schema.json` and returns retained monitor records for heartbeat and freshness probes; `state`, `failed`, and `summary` query parameters filter and summarize repeated monitor failures for operator triage. Active monitors are checked by the daemon scheduler when due. `service_trace` responses follow `docs/dev/contracts/service-trace-response.v1.schema.json`, with summary and activity records covered by the matching trace schemas. Incident activity responses follow `docs/dev/contracts/service-incident-activity-response.v1.schema.json`. `POST /api/service/profiles/<id>`, `POST /api/service/profiles/<id>/freshness`, `POST /api/service/profiles/<id>/seeding-handoff`, `POST /api/service/sessions/<id>`, `POST /api/service/site-policies/<id>`, `POST /api/service/monitors/<id>`, `POST /api/service/providers/<id>`, and `POST /api/service/browser-capability-registry/<collection>/<id>` persist service config records through the service worker queue, and `DELETE` on the same entity paths removes persisted records through the same queue where supported. Profile, session, site-policy, monitor, and provider mutation responses follow `docs/dev/contracts/service-*-upsert-response.v1.schema.json` and `docs/dev/contracts/service-*-delete-response.v1.schema.json`. Browser capability registry upserts follow the dedicated upsert response schema. Job cancel, browser retry, incident acknowledgement or resolution, and remedy apply responses follow the matching operator remedy response schemas under `docs/dev/contracts/`, including `service-remedies-apply-response.v1.schema.json` for `POST /api/service/remedies/apply`. Service reconcile responses follow `docs/dev/contracts/service-reconcile-response.v1.schema.json`. The path ID is authoritative; requests with a conflicting nested `id` field are rejected. Profile mutations reject `caller_supplied` profiles without `userDataDir` and `per_service` profiles with more than one `sharedServiceIds` entry. Session mutations infer `owner` from `agentName`, then `serviceName`, when `owner` is omitted; `profileId` must reference a persisted profile, and profile `sharedServiceIds` allow-lists are enforced. `service_profile_freshness_update` and `POST /api/service/profiles/<id>/freshness` merge bounded-probe profile freshness evidence without requiring clients to replace the whole profile. The collection endpoints return the same compact arrays as the MCP resources: `profiles`, `sessions`, `browsers`, `tabs`, `monitors`, `sitePolicies`, `providers`, `challenges`, `displayAllocations`, `remoteViewRoutes`, `routePool`, `viewerLeases`, and `browserCapabilityRegistry`. Site-policy collections also include `sitePolicySources` so operators and clients can see whether each effective policy came from config, persisted state, or built-in defaults. Run `pnpm test:service-config-live` to validate HTTP and MCP mutation parity for profiles, sessions, site policies, monitors, providers, and browser capability registry upserts.

Effect-capable service requests must be attributable before they can enter the daemon queue. Supply nonempty `serviceName`, `agentName`, and `taskName` labels for HTTP, generated-client, and MCP requests. An authenticated dashboard request may use its dashboard identity instead, while a local MCP stdio request receives the local MCP process identity and request ID. Unauthenticated HTTP or generated-client requests without all three labels fail before relay and cannot launch a browser. Label-optional service collection reads remain no-launch operations; run `pnpm test:service-collections-no-launch` to verify CLI, HTTP, MCP, and generated-client parity plus the fail-closed HTTP effect boundary.

Use `action: "view_takeover"` with `params.browserId`, `params.sessionName`, `params.streamId`, `params.provider`, and `params.openMode` when an RDP or Guacamole viewer should take over or reconnect without closing or relaunching the browser. Successful requests return `status`, `providerMode`, `viewerLeaseId`, `lastViewerEvent`, and `serviceEventId`, and they retain a `viewer_takeover_requested` service event for later dashboard, HTTP, MCP, and service trace inspection. For retained routes, use `service_viewer_lease_request`, `service_viewer_lease_heartbeat`, `service_viewer_lease_release`, and `service_controller_lease_takeover` to track observers, keep viewer leases fresh, release viewers, and make controller ownership auditable. Routes with `providerMode: "single_viewer"` reject additional active viewers; controller requests reject an existing controller unless the caller uses the explicit takeover action.

Dashboard viewer reconnect derives lease authority from the browser's service-owned `rdp_gateway` stream, even when the selected presentation stream is CDP-backed. Synthetic daemon stream identifiers are never submitted as remote-view route IDs. Remote-view lifecycle requests use a bounded extended dashboard proxy budget, and typed backend failure codes remain visible in the reconnect message.

The workspace viewport treats browser lifecycle and presentation connection as separate state. A healthy retained browser stays in Active while its RDP or CDP presentation reconnects. The compact View menu names sources as Desktop, Live page, or Snapshot and removes duplicate provider choices. A usable explicit selection is preserved; otherwise the viewport selects a ready source and makes one bounded route or observer reconnect attempt for the current binding. If that does not restore the view, the operator gets one Retry connection action. Take control remains explicit, and route reattach, viewer reconnect or release, reload, and Guacamole input settings are available under Advanced connection controls. Automatic recovery never takes control, releases a viewer, launches another browser, or mutates its profile.

Top-level `browserId` and `sessionName` on `POST /api/service/request` or MCP `service_request` are reuse route hints, not action parameters. Access-plan copied requests include them when `decision.profileReuse.recommendedAction` is `reuse_existing_browser`, and HTTP, MCP, and client helpers route ordinary tab and browser commands to that existing daemon lane. Agent Browser validates a complete pair against the current access plan, rejects a contradictory browser or session before browser effects, and attaches the exact compatible retained browser instead of launching another profile process. A direct launch that selects a profile already backed by a live retained browser is rejected unless the request uses those route hints or sets `allowDuplicateProfileLane: true` for reviewed isolation or throwaway browser behavior. Action-specific `params.browserId` and `params.sessionName` remain scoped to actions such as `view_takeover`.

HTTP and MCP normalization rejections include machine-readable failure recourse. Route conflicts preserve their exact code in the immediate response and append-only failure journal, report `effectState: "no_effect"`, and direct the client to refresh the access plan and submit its exact route.

Pre-dispatch validation failures preserve their typed journal code, report
`phase: "ingress_validation"` and `effectState: "no_effect"`, and return the
journal request ID as HTTP `id` or MCP error `data.requestId`. Correct invalid
requests before resubmitting. Runtime provenance uses the server's deployment
environment; clients cannot submit `runtimeEnvironmentId`.

`desktop_interaction_authority_required` stops before desktop input and reports
the `profile_access` axis, `child_admission` phase, and
`effectState: "no_effect"`. Inspect the Service trace and compare the controller
lease `viewerId` with the interaction `agentName` before any new attempt. Never
change identity labels to borrow controller authority.

Controller takeover rejected with `desktop_input_route_fence_contended` reports
the exact code, `file_lock_wait`, and `no_effect` before authority changes.
Inspect Service status and trace to resolve contention before a new attempt;
`inspect_before_retry` does not authorize automatic replay. The same error from
other actions remains conservative because earlier effects may have occurred.

Authorized native Service lane title and URL reads bind their exact target without activating its
native tab or raising the browser. Explicit workspace focus and tab selection
still activate the addressed target. This lets background metadata reads
preserve the person's foreground desktop.
Managed tasks sharing one browser preserve the currently visible tab when
another task reads its title or URL; an explicit focus operation selects it.
After a managed task closes, replaying its retained tab-creation request returns
`browser_session_tab_request_target_closed` and does not launch a replacement.
On retained session browser routes, authenticated operator focus requests sharing
a declared desktop queue in
admission order across clients and runtime lanes within one host. The queue
holds through native selection, and the operator proof is checked again after
waiting. Different desktop allocations remain independent. Waiting uses the
request timeout, or ten seconds when none is supplied; inspect pending focus
work before submitting another explicit selection after a wait expires.
Managed view_focus marked as an operator request also requires current authenticated
operator authority. An unbound request is rejected before selecting its target;
ordinary explicit managed focus keeps its existing behavior.

A retained-browser identity rejection such as
`runtime_handoff_orphan_browser_hint_mismatch` is a failed resolution, not a
successful retryable convergence response. Inspect the profile recovery plan
before retrying; do not change the handoff's browser identity or automatically
reopen a replacement. This rejection reports no effect and does not establish
that the browser is permanently lost. Transient adoption and incomplete
presentation receipts retain their separate convergence behavior.

Profile ACL admission denials preserve `profile_access_denied` on the
`profile_access` axis with `no_effect`. The response includes the planner's
`profileAccessDecision`, subject and identity assurance, missing permission, and policy
revision; its recovery action is to inspect Profile access policy. Use the
same credential when following that read-only action. Do not change caller
labels, seed a profile, or retry a denied operation to bypass its policy.
Pre-dispatch denials have no job; join their request ID to the failure journal.
Access-plan permission and occupancy denials take priority over freshness or
seeding advice. Follow the blocking policy or occupancy inspection action in
`decision.recommendedAction` and the exact `profileAccess.decision.nextAction`.

Authenticated service requests record the validated principal and its assurance
in job and terminal provenance, including profile policy mutations. Service,
agent, and task labels remain attribution and cannot replace that actor.
An oversized decision is explicitly marked
`profileAccessDecisionOmitted: record_size_limit` in journal details.

`service_tab_route_mismatch` means the supplied handle conflicts with the routed
browser or session. It stops at `child_admission` with `effectState: "no_effect"`.
Compare the explicit session selector with the original handle, or use the
handle alone so Service can route it. Keep the handle identity unchanged.

Child-resource authority denials report `axis: "profile_access"`,
`phase: "child_admission"`, and `effectState: "no_effect"` before the guarded
operation. `profile_child_subject_mismatch` requires your own service tab
handle; do not impersonate its owner. `profile_child_permission_not_inherited`
requires inspecting the current profile policy. `profile_child_owner_connection_still_active`
requires using the owning connection or waiting for its release.
`profile_child_explicit_reconnect_required` requires an explicit authorized
reconnect. These denials prohibit blind retries and changing identity labels
to acquire another client's child resource.

The guarded service read surface has MCP parity: contracts, access-plan, profile lookup, per-profile readiness, allocation, seeding handoff, service collections, incidents, events, jobs, and incident activity all have matching HTTP and MCP read paths. Agents should usually start with MCP `service_access_plan` or `agent-browser://access-plan{?...}` because it returns the service-owned profile decision, readiness, policy, providers, retained challenges, monitor findings, and copyable queued request before browser control is requested. Use narrower resources such as profile lookup, readiness, allocation, or seeding handoff only when the caller already knows it does not need the full recommendation.

MCP `agent-browser://profiles/{profile_id}/allocation` mirrors `GET /api/service/profiles/<id>/allocation` for agents that need one profile's lease, holder, conflict, recommended-action, and readiness state without fetching the full profile collection.

MCP `agent-browser://profiles/lookup{?query,hostname,profileId,profileName,serviceName,targetServiceId,targetServiceIds,siteId,siteIds,loginId,loginIds,accountId,accountIds,authenticationState,freshnessState,tag,url,readinessProfileId,browserBuild}` mirrors `GET /api/service/profiles/lookup` for agents that need the narrower no-launch profile selector response instead of the richer access-plan recommendation. The lookup and access-plan selectors accept `accountId`, `accountIds`, `url`, and `browserBuild`; access-plan selectors also accept `browserHost`, `viewStreamProvider`, `controlInputProvider`, and `displayIsolation` when the caller needs to preserve a remote viewport posture. URL hints derive the matching site policy identity when the origin is known.

MCP `agent-browser://access-plan{?serviceName,agentName,taskName,targetServiceId,targetServiceIds,siteId,siteIds,loginId,loginIds,accountId,accountIds,url,sitePolicyId,challengeId,readinessProfileId,runtimeProfile,browserBuild,browserHost,viewStreamProvider,controlInputProvider,displayIsolation}` mirrors `GET /api/service/access-plan` with the same account, URL, runtime-profile, browser-build, browser-host, view-stream, control-input, and display-isolation hints for software clients and agents that need the full no-launch recommendation. For RDP/manual/remote-headed login, payment, or challenge-style work, `decision.oneTimeProfileRecommendation` either plans a deterministic `managed_one_time` runtime profile when no durable profile was selected, or warns when the caller supplied an unknown one-time `runtimeProfile`.

MCP `service_profile_freshness_update` mirrors `POST /api/service/profiles/<id>/freshness` for serialized profile freshness updates. MCP `agent-browser://profiles/{profile_id}/seeding-handoff{?targetServiceId,siteId,loginId}` mirrors `GET /api/service/profiles/<id>/seeding-handoff` for handoff reads. MCP `service_profile_seeding_handoff_update` mirrors `POST /api/service/profiles/<id>/seeding-handoff` for detached seeding lifecycle changes such as launched, waiting for close, closed unverified, verification pending, fresh, failed, or abandoned. HTTP `POST /api/service/monitors/<id>`, HTTP `DELETE /api/service/monitors/<id>`, MCP `service_monitor_upsert`, MCP `service_monitor_delete`, `upsertServiceMonitor()`, and `deleteServiceMonitor()` persist monitor definitions. Active monitors are checked by the daemon scheduler when due; use HTTP `POST /api/service/monitors/run-due`, `browser_discover` administration metadata for `service_monitors_run_due`, `runDueServiceMonitors()`, or `agent-browser service monitors run-due` to run due active monitors immediately. Use HTTP `POST /api/service/monitors/<id>/pause`, HTTP `POST /api/service/monitors/<id>/resume`, MCP `service_monitor_pause`, MCP `service_monitor_resume`, `pauseServiceMonitor()`, `resumeServiceMonitor()`, or the matching CLI commands to quiet or restore a monitor without clearing health history. Use HTTP `POST /api/service/monitors/<id>/triage`, MCP `service_monitor_triage`, `triageServiceMonitor()`, or `agent-browser service monitors triage <id>` to acknowledge the related monitor incident and reset reviewed failures together. Use HTTP `POST /api/service/monitors/<id>/reset-failures`, MCP `service_monitor_reset_failures`, `resetServiceMonitorFailures()`, or `agent-browser service monitors reset <id>` after a reviewed failure has been triaged and the retained failure evidence should remain available. Use HTTP `POST /api/service/remedies/apply?escalation=monitor_attention`, MCP `service_remedies_apply`, `applyServiceRemedies()`, or `agent-browser service remedies apply --escalation monitor_attention` to apply all active monitor remedies in one serialized operation. Use `escalation=browser_degraded` after operator review to batch retry enablement for active degraded-browser incidents. Use `escalation=os_degraded_possible` only after host inspection to batch the existing faulted-browser retry remedy for active OS-degraded-possible incidents.

Software clients can use this TypeScript-shaped payload for `POST /api/service/request`:

```ts
import {
  attachServiceTabCdp,
  createServiceRequest,
  requestServiceCdpDetach,
  releaseServiceTabHandle,
  evaluateServiceTab,
  getServiceTabDiagnostics,
  requireServiceTabHandle,
  postServiceRequest,
  requestServiceTab,
  requestServiceTabFromAccessPlan,
  summarizeServiceSharedProfileAcquisition,
} from '@agent-browser/client/service-request';

const request = {
  serviceName: 'JournalDownloader',
  agentName: 'article-probe-agent',
  taskName: 'probeACSwebsite',
  siteId: 'acs',
  action: 'navigate',
  params: {
    url: 'https://example.com',
    waitUntil: 'load',
  },
  jobTimeoutMs: 30000,
};

const result = await postServiceRequest({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  request: createServiceRequest(request),
});

const tab = await requestServiceTabFromAccessPlan({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceName: 'JournalDownloader',
  agentName: 'article-probe-agent',
  taskName: 'probeACSwebsite',
  siteId: 'acs',
  loginId: 'acs',
  url: 'https://example.com',
  jobTimeoutMs: 30000,
});

const sharedProfile = summarizeServiceSharedProfileAcquisition(tab);
const handle = requireServiceTabHandle(tab);

await attachServiceTabCdp({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceName: 'JournalDownloader',
  agentName: 'article-probe-agent',
  taskName: 'probeACSwebsite',
  serviceTabHandle: handle,
  cdpAttachmentAllowed: true,
});

await evaluateServiceTab({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceTabHandle: handle,
  script: 'document.title',
  timeoutMs: 1000,
  maxReturnBytes: 4096,
});

await getServiceTabDiagnostics({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceTabHandle: handle,
  includeScreenshot: true,
  maxConsoleEntries: 10,
  maxErrorEntries: 10,
  maxRequestEntries: 10,
});

await requestServiceCdpDetach({
  baseUrl: `http://127.0.0.1:${streamPort}`,
  serviceTabHandle: handle,
});
```

The private workspace package `@agent-browser/client` is generated from the
service request schemas. Run `pnpm generate:service-client` after changing
`docs/dev/contracts/service-request*.json`, and run `pnpm test:service-client`
to verify generated files, helper types, typed service command responses,
service request helpers, and observability helpers are current, including
package export resolution through `@agent-browser/client`. `postServiceRequest`
and `requestServiceTab` return `ServiceRequestResponse`, the standard service
command envelope with `success`, optional `data`, optional `error`, optional
`warning`, and action-specific fields. Every action currently listed in
`docs/dev/contracts/service-request.v1.schema.json` gets a typed `data` shape
through
`ServiceRequestDataForAction`; `requestServiceTab` returns typed `tab_new`
data with a `serviceTabHandle` when the service can bind the request to a
service-owned tab. Use `getServiceTabHandle()` or `requireServiceTabHandle()`
for follow-on work instead of reconstructing browser, session, profile, tab, or
target identity from process lists or DevTools scans. The handle includes
stale-state fields so clients can fail closed when the tab or browser has
already gone away. `requestServiceTabFromAccessPlan()` is the named bridge
helper for callers that already have a no-launch access-plan response; it uses
the same request shaping as `requestServiceTab()`. Use
`summarizeServiceSharedProfileAcquisition()` on either the access-plan response
or the tab response when software needs a compact requested profile, planned
profile, retained browser/session hints, tab handle, acquisition mode, and
duplicate-process policy summary without parsing raw `decision.profileReuse` or
action-specific response data. When site policy and the access plan allow CDP
attachment, use `attachServiceTabCdp()` with that valid handle to receive a
service-owned attach descriptor, then call `requestServiceCdpDetach()` when the
client is finished. Detach preserves the browser process by default, so browser
lifecycle remains owned by agent-browser rather than the caller. When a client
is finished with its leased tab, call `releaseServiceTabHandle()`. It recovers an
identity-verified retained connection when needed, closes the exact authorized
target and verifies removal plus survival of observed peer targets before
marking the tab closed. Unverified requested cleanup fails and preserves the
handle for diagnosis; inspect the request's service trace before retrying.
`tab_close` honors `targetId`, `tabId`, or `serviceTabHandle`, rejects conflicting
selectors, and enforces current child close permission for service requests.
It never falls back from an explicit target to the active tab. The returned
`closed` number is the former attached-tab index; `targetRemovalVerified` proves
physical closure. Explicit release-only or `closePhysicalTab: false` requests
release logical custody without claiming physical closure. Use
`evaluateServiceTab()` for bounded JavaScript reads against the same valid
handle; it requires `timeoutMs` and `maxReturnBytes`, returns URL/title and
truncation metadata, and refuses missing or stale handles before posting the
request. Use `getServiceTabDiagnostics()` to collect a compact bundle for the
same handle with URL/title, browser/session/tab/profile metadata, readiness
rows, route/view metadata, console and page errors, recent request summaries,
snapshot summary, caller context, trace filters, and an optional screenshot
path. Diagnostics also return `controlPlaneAttestation`; callers should allow
effect-capable input only when `complete` is true and `missingProofs` is empty.
That proof requires the current owner generation, browser process start
identity and current exclusive profile lease to agree in one persisted service
snapshot. Owner custody requires either the current transfer receipt or an exact
managed-launch lifecycle record for the current boot, owner generation and process.
`ownerCustody` identifies that basis; an absent transfer receipt is never invented.
On Linux, remote-headed `displayOwner` evidence also checks the X socket peer
against the configured route user. Missing or conflicting ownership adds
`display_owner` to `missingProofs`; X access alone cannot establish ownership.
Route-bound launch rejects that mismatch before granting access or starting Chrome.
Inspect the returned failure correlation ID and repair the route/display binding
before retrying. When user isolation hides the route account UID, a bounded
read-only helper observes socket ownership outside that namespace. Its peer PID
and process start time must match the local observation; UID65534 is not ownership
proof. Runtime isolation remains enabled. If X access must be granted, the existing
sudoers-restricted helper runs in a separate bounded user-manager unit. Grant
failures retain up to 1024 characters of stderr and direct callers to
`inspect_privileged_display_grant`. A timeout leaves grant effects uncertain even
when the browser reservation rolls back.
Lease metadata from an older valid handle is checked against the current tab and
session records. A runtime name is accepted as an alias only when it matches the
current profile's configured directory hint. Retained-browser requests also accept
that configured runtime name or its catalog ID, provided current-owner selection,
physical directory and browser endpoint evidence agree. A request targeting an
existing session without a profile selector inherits that verified owner's
profile, ahead of host startup defaults. Explicit selectors, including nested
fields, must still agree with the current owner. Background reconciliation
preserves tab ownership and grants changed after its probe began. Navigation
updates page metadata without replacing child custody. Native commands supplied
with a tab handle validate its current child permission and select its exact
target before navigation or input; conflicting target selectors are rejected.
Service requests without a handle resolve explicit target/index selectors to
current child custody. Without a selector, they use the caller's active owned
tab or sole owned tab; an ambiguous or unattributed target is refused. Released, foreign or
conflicting identities remain denied. `service_tab_profile_selector_conflict`
identifies an explicit selector that disagrees with the current handle, including
one supplied in `params`; compare that field with the current profile before retrying. Use
`classifyServiceControlPlaneAuthority()` to convert that proof and the current
handle into an explicit `unavailable`, `observation_only`, or `effect_capable`
decision. Use `probeServiceTab()` or
`requestServiceProbe()` when a software client
needs a generic identity, account, readiness, or page-state probe for the same
leased tab. Probe recipes are provider-neutral and bounded by `timeoutMs` and
`maxReturnBytes`; clients provide detectors such as `url_title`,
`selector_text`, `evaluate`, or `client_evidence`, and can include
`probe.recordFreshness` to merge target and account freshness evidence into a
service profile without replacing the whole profile. Use
`runServiceUiAction()` or `requestServiceUiAction()` when the client needs a
bounded generic UI recipe against the same valid handle instead of direct CDP
`Input`, `DOM`, or small `Runtime` scripts. The recipe can include `find`,
`focus`, `fill`, `type`, `select`, `menu_select`, `click`, `semantic_click`,
`wait`, `clear`, and guarded `dialog` steps, with provider-specific selectors
or labels supplied by the client. `semantic_click` requires one exact,
unique accessibility role and name match through a bounded `role_name` locator;
it rejects missing or duplicate matches before activation. agent-browser owns
the handle validation, action count, timeout,
text caps, per-step page evidence, trace linkage, and optional diagnostics on
failure; the client owns website-specific instructions and business
interpretation.
Use `captureServiceNetwork()` or `requestServiceNetworkCapture()` when the
client needs capped network evidence for the same valid handle instead of
subscribing to raw `Network` CDP events. The recipe can filter by URL pattern,
method, resource type, and status, and must include `maxEvents` plus a bounded
timeout. Metadata is returned by default with headers redacted. Response bodies
require `captureBodies: true` and a positive `maxBodyBytes`; returned bodies
include truncation metadata.
Use `transferServiceFiles()` or `requestServiceFileTransfer()` when the client
needs a generic file input or download capture routine for the same valid
handle instead of direct `DOM.setFileInputFiles`,
`Browser.setDownloadBehavior`, or `Page.setDownloadBehavior` calls. The recipe
can include an `upload` block with a selector or visible `labelText`, explicit
`files`, `allowedPaths`, and `maxFiles`, and/or a `download` block with a click
selector, `directory`, `allowedDirectories`, optional expected file name, and
optional `maxBytes`. agent-browser owns path allowlist checks, selected file
name verification where available, download event capture, compact file
metadata, trace linkage, and optional diagnostics on failure; clients own
website-specific selectors, labels, and business interpretation.
Use
`refreshServiceTabHandle()` or `requestServiceTabHandleRefresh()` when a
previously leased handle may be stale and the client needs a generic
classification or repair before more work. The refresh action accepts stale
handles, returns candidate evidence, and supports `reject_only`,
`reuse_compatible`, `open_if_missing`, or `replace_duplicates` repair policies
using the current service session and optional `desiredUrl` hint.
Compatible reuse requires canonical Service State custody for the same caller.
`open_if_missing` persists a canonical replacement when no caller-bound target
exists. `replace_duplicates` closes only compatible same-caller targets and
preserves foreign or unattributed peers. Structured refresh responses include
`duplicateCleanupAttempted`, `peerCleanupAttempted`, and nested
`duplicateTargetCleanup` evidence. `service_remote_view_route_preflight`, HTTP
`GET /api/service/remote-view/route-preflight`, MCP
`service_remote_view_route_preflight`, and `getServiceRemoteViewRoutePreflight()`
return a no-launch `fastPreflight` summary with component evidence for the
selected acquisition plan, Guacamole route URL, retained Guacamole and RDP
readiness, display access, and route desktop state. Remote-view route and lease
actions return typed route checkout,
route release, viewer lease, and controller lease metadata. Use
`service_remote_view_browser_reattach` when a retained RDP browser should be
shown again without launching or acquiring its profile, and use
`service_remote_view_route_switch` when a specific browser must be rebound to a
different available or parkable Guacamole route. When both route slots are
occupied, route switch can park another live browser's route surface and returns
`routeSwitchParking` with the parked browser and release evidence.
Reattach requires configured presentation capacity and reserves the exact bound
slot at recovery priority before changing route state. It rejects active human
control, focuses and maximizes the exact retained browser, then independently
re-observes process-bound X11 state. Checkout reports `attached_ready` only when
the browser is mapped, non-minimized, on the visible workspace, active or
topmost, within approved geometry, and unobscured. Missing process, display, or
scene evidence returns a typed operator-presentation blocker without launching
a replacement or changing route records. Route switch retains its existing
recovery reservation contract. Both operations release granted recovery leases;
`not_configured` remains compatibility evidence for route switch only and is not
reattach authority.
Route switch treats that reservation as an atomic migration: the moving
browser may remain active on its source slot, an occupied destination keeps
its current browser until parking, and checkout transfers the leased
destination before the recovery lease is released.
The returned browser and RDP stream records include `attachability` evidence so
clients can distinguish attached, reattachable stale-route, disconnected-viewer,
and closed-browser states.
Use
`pnpm test:remote-view-route-preflight-timing` to validate the isolated
no-launch HTTP/client route-preflight path and bounded latency without starting
a browser. Use
`requestServiceRemoteViewOpen()` or
`agent-browser remote-view open <url> --runtime-profile <id> --browser-build
chromiumQ --view-stream-provider rdp_gateway --job-timeout-ms 120000`
when a caller needs the service to
select the route binding, launch or reuse a remote-headed browser on that bound
display, open the requested tab, check visible browser window evidence on the
selected route display, and return dashboard and external route URLs without
hand-editing Guacamole, display, Xauthority, or CDP fields.
`--job-timeout-ms` sets the positive per-request service control-plane timeout
for this open. Use it when a durable-profile or remote-display launch can
legitimately outlive the daemon's shorter default; it does not change the
daemon-wide `--service-job-timeout` setting.
For a security-sensitive Google profile that was seeded in ordinary non-CDP
Chrome and then closed normally, add `--manual-login-launch`. This preserves
the minimal headed Chrome flag posture used by `runtime login --attachable`
and opens the requested URL as Chrome's initial destination, while keeping CDP,
Route B visibility, and service-owned lifecycle control. The initial
same-origin target is reused instead of replacing a blank CDP-created tab.
It does not perform sign-in or pairing and must target the exact seeded
profile and browser build.
When `AGENT_BROWSER_RDP_ROUTE_POOL_JSON` is present, the CLI copies that
fresh route-pool array into the `remote_view_open` request unless the caller
already supplied `--route-pool-entry-json`. This keeps route-pool readiness
output request-scoped and prevents a long-running daemon from selecting a
stale retained route record.

Service status exposes `presentationCapacity` when durable presentation-slot
authority is configured. This read-only projection reports arbitrary-size slot
state counts, admitted and hard limits, human and recovery reserves, queued
demand by priority, oldest wait age, and redacted binding warnings. A logical
browser consumes no slot until presentation is explicitly requested, and
reading capacity never launches a browser or opens a route.
Service status also exposes the redacted `desktopEvidencePolicy` used by the
CLI, HTTP API, MCP, generated client, and dashboard. Use CDP for DOM,
accessibility, viewport, canvas, and page-pixel evidence. Request a desktop
evidence episode only for browser chrome, extension UI, password-manager or
passkey prompts, native dialogs, OS windows, or stacking and occlusion that CDP
cannot observe. A generic CDP timeout or failure is diagnostic evidence, not
permission to fall back to desktop capture. Browser-external classification
requires paired CDP absence evidence, and capture requires an exact
capture-ready proof before and after the frame. Biometric, secure-desktop, PIN,
master-password, and consent surfaces return a human continuation. When service
status reports `controlled_x11_exact_generation_required`, configured
production input is limited to the closed `p131-controlled-x11-v1` recipe and
still requires admission by the exact selected immutable generation. That
admission does not authorize credential, private-profile, arbitrary-input, or
general desktop-control workflows.
When the bound browser already has a live same-origin target for the requested
URL, route-bound repeat opens reuse that target and include
`tabAcquisitionDecision="reused_compatible_target"` plus
`duplicateTargetCleanup` evidence instead of accumulating duplicate tabs.
`requestServiceRemoteViewOpen()` rejects handoff success unless
`operatorVisible.state="ready"`; dry-runs are allowed as `not_checked`, and
infrastructure-only callers must pass `allowInfrastructureOnlyReadiness: true`
explicitly. Use `summarizeServiceRemoteViewOpenProof()` to log one compact
route, tab, profile, and visual-proof line, or
`requireServiceRemoteViewOpenOperatorVisible()` when validating a response from
lower-level HTTP or MCP calls. The success response uses the final
post-checkout proof and also includes `preCheckoutOperatorVisible` plus
`finalOperatorVisible` for audit. If post-launch or final route verification
fails, a newly launched browser is closed before the typed error is returned;
reused retained browsers keep the browser process and clean up only the opened
tab when possible. This is the default one-command path for
operator-controlled Guacamole/RDP browser sessions. The legacy
`--provider rdp_gateway` spelling remains a compatibility alias for this
subcommand, but `--view-stream-provider rdp_gateway` is canonical because
`--provider` means cloud browser provider elsewhere. Successful responses
include `operatorVisible`; clients should require
`operatorVisible.state=ready` before claiming the handoff is visible to the
operator. `operatorVisible` also includes selected target evidence and route,
display, browser, tab, stream, and Guacamole component states so clients can
render the same proof vocabulary without inferring it from separate fields.
Successful automation-capable opens return the same valid `serviceTabHandle`
both at the top level and under `tab.serviceTabHandle`, so the next bounded
evaluate, probe, or UI action does not need a second `tab_new` request. Read it
with `getServiceTabHandle(response)` or
`summarizeServiceRemoteViewOpenProof(response).serviceTabHandle`. Generic
`tab_new` rejects route selection fields before queueing because its cold-launch
path does not own presentation-route acquisition. Use
`requestServiceRemoteViewOpen()` for route-bound work.
When a route-pool entry omits an explicit `displayAllocationId`, Agent Browser
derives the allocation identity from the stable route identity rather than the
reusable X11 display number. A released historical allocation for `:10`
therefore cannot govern a different route that later uses `:10`.
When the browser window is visible but the selected tab URL does not match the
requested URL, `operatorVisible.state` is `wrong_tab` while the display
component can still report browser-window visibility. When the display and tab
are ready but the route has no ready Guacamole operator URL,
`operatorVisible.state` is `guacamole_route_unavailable`. When the selected tab
has no CDP target ID, `operatorVisible.state` is `cdp_target_unavailable`.
When retained route-pool metadata points at a stale route allocation,
`operatorVisible.state` is `stale_route_record`.
Responses include `browserBuildProof` with the requested browser build,
selected browser build, executable path when known, and mismatch state so a
requested `stock_chrome` handoff cannot silently look like a stealth Chromium
launch.
When a likely one-time operator handoff omits `runtimeProfile`, the request
uses a deterministic `managed_one_time` runtime profile for that task so
retries reuse the same lane and retained cleanup can remove abandoned task
state. If the caller instead passes a runtime profile that is not a known
service profile, the response includes `oneTimeProfileWarning` with the
requested profile as `operator_supplied`, a recommended `managed_one_time`
profile class, and a deterministic recommended profile id.
Observer-lease acknowledgement preserves the current embedded desktop frame,
including a frame that is still connecting. Use **Reload view** under Advanced
connection controls when an explicit frame reload is needed.

Successful non-dry-run opens return an authenticated durable URL in
`externalUrl` and `handoffUrl`, shaped as `/remote-view/<handoff-id>`. Keep
`providerExternalUrl` and URLs under `routeBinding` only as evidence for the
current provider connection. Opening the durable URL after dashboard login
queues `service_remote_view_handoff_resolve` and requires the original browser
tab. An expired CDP target ID cannot be replaced by matching another tab's URL.
With the retained target verified, it also reacquires expired Guacamole
route state with the original view stream and control-input posture. If the
request crosses the authenticated dashboard boundary, its response omits
provider route, embed, and health URLs; those infrastructure values are never
sent to the operator's browser. When the dashboard is reached through a
non-local origin, its CDP screen sockets use the authenticated same-origin
`/api/stream/<port>` WebSocket proxy instead of presenting loopback URLs to the
operator's browser. Durable resolution reserves up to 30 seconds for serialized
Service State contention within its existing 90-second job budget. If the
original daemon is gone, the resolver requests adoption of the exact retained
browser identity. It never substitutes a raw provider URL, launches a
replacement browser, opens a replacement target, or replays navigation during
ordinary resolution. When the request is served by a staged dashboard
candidate and resolves ready, that authenticated response atomically selects
the candidate after revalidating its exact presentation receipt. The dashboard
renders only after the resulting presentation receipt matches the dashboard deployment,
logical browser, daemon owner generation, process identity, target, and
requested provider. Until then it reports a
retryable converging state on the same durable URL. Resolution fails closed when
neither the retained target nor a current intent-matching target exists. A tab
recorded as deliberately closed stays closed until the operator
explicitly chooses **Reopen task** on the retained-link page or **Reopen tab** in the native viewer; that explicit action is the separate path
that may open and navigate a replacement target.
Software clients should call `requestServiceRemoteViewHandoff()` when they
need a link for a user. It returns only `handoffId` and `handoffUrl`, so callers
cannot accidentally publish the current Guacamole connection URL.
`requestServiceRemoteViewOpen()` also requires a durable handoff URL for real
opens by default. Set `allowRawProviderUrl: true` only for an explicit
provider-diagnostic workflow against a legacy or infrastructure-only runtime.
Pass the access plan's `browserId` and `sessionName` at the top level when
opening a remote view. The helper preserves these daemon-routing fields and
matching handoff metadata so resolution returns to the selected browser session.
Reopening a retained durable URL preserves the original tab's client access
record. If that record is missing, handle operations fail before browser effects
with `profile_child_access_record_missing`; inspect the Service trace rather
than retrying or reconstructing a grant from a returned handle.
Dry runs return `operatorVisible.state=not_checked`. A typical HTTP
request is:

Global flags may appear before or after `remote-view open`. Use `--session`
for the agent-browser daemon session, and use `--session-name` for saved
browser state. For a Facebook-style operator handoff, the durable one-liner is:

```bash
agent-browser --json remote-view open https://www.facebook.com/ --runtime-profile last30days-facebook --browser-build chromiumQ --view-stream-provider rdp_gateway --service-name codex --agent-name Codex --task-name "Open browser task" --origin-kind agent
```

```json
{
  "serviceName": "ManualAuth",
  "agentName": "codex",
  "taskName": "manual-auth",
  "runtimeProfile": "stealthcdp-default",
  "browserBuild": "chromiumQ",
  "action": "remote_view_open",
  "url": "https://www.linkedin.com/",
  "params": {
    "viewStreamProvider": "rdp_gateway"
  }
}
```

The equivalent service request field is top-level
`"manualLoginLaunch": true`. Use it only for a headed
`remote_view_open` after the operator has seeded and closed the exact profile;
the requested URL becomes Chrome's initial destination and the resulting
same-origin target is reused. Headless requests fail closed.

`createServiceControllerLeaseTakeoverRequest()` and `takeoverServiceControllerLease()` place route/viewer convenience fields and `expiresAt` only in `params`. Browser and session identity stay in the top-level service envelope; an explicit convenience value overrides the matching `params` value without changing the caller object.

Use route descriptors as structured diagnostic data.
`routeDescriptor.localEmbedUrl` and `dashboardEmbedUrl` are for dashboard and
harness embedding; `routeDescriptor.publicOperatorUrl` and `externalUrl`
identify the current provider route; `routeDescriptor.healthUrl` is for
readiness checks. Clients should
pass route-pool entries or route descriptors through the request instead of
parsing Guacamole hashes, XRDP displays, or Xauthority details. Run
`agent-browser doctor remote-view --json`,
`pnpm test:remote-view-open-fixture-live`, and
`pnpm test:rdp-guac-many-to-many-live` before calling a workstation ready for
the default remote-control lane. The remote-control JSON keeps aggregate
install health separate from its effective gate:
`remoteControl.installDoctorReady` is the raw embedded install-doctor result,
while `remoteControl.installReady` is the single-route classification.
Duplicate-profile pressure may appear in
`remoteControl.nonBlockingInstallIssueCodes` only when it is the sole install
issue and readiness-impacting resource candidates are zero. The embedded
install warning remains visible, and `remote-view open` still rejects a
same-profile retained browser or lease conflict. Set
`AGENT_BROWSER_REMOTE_VIEW_OPEN_TIMEOUT_MS` when slow Guacamole, XRDP, or
operator-window proof paths need more than the fixture smoke default. Use
`requestServiceRemoteViewRouteCheckout()`,
`requestServiceRemoteViewRouteRelease()`, `requestServiceViewerLease()`,
`releaseServiceViewerLease()`, and `takeoverServiceControllerLease()` when a
software client needs to allocate a retained Guacamole or RDP route, attach an
observer, take over control, or release the route without hand-building the
underlying service request. `requestServiceTab`, `createServiceTabRequest`, and
`createServiceTabRequestFromAccessPlan` accept an access-plan response so
software clients can queue the planned tab request without manually unpacking
`decision.serviceRequest.request`. Explicit call fields such as `url`,
`params`, `jobTimeoutMs`, or caller labels override the planned defaults.
When `decision.profileReuse.recommendedAction` is `reuse_existing_browser`, the
planned request includes top-level `browserId` and `sessionName` route hints so
the request drains through the compatible retained browser's daemon queue rather
than creating another equivalent browser/profile lane. Use
`allowDuplicateProfileLane: true` only when a caller intentionally needs a
separate browser/profile lane for reviewed isolation or throwaway work.
When an access plan reports `manualSeedingRequired` with `seedingHandoff`,
these helpers throw before posting `/api/service/request` unless the caller
explicitly passes `allowManualAction: true`; show the handoff to the operator
and retry the same identity request after seeding instead. The copied
`decision.serviceRequest.request` also carries `blockedByManualAction` and
`manualSeedingRequired` markers for this state, and direct HTTP or MCP
submissions carrying both markers are rejected unless they also include
`allowManualAction: true`. When an access plan requires CDP-free browser
operation, the same helpers throw because the current service request path is
CDP-backed. Direct HTTP or MCP submissions carrying `requiresCdpFree: true`
with `cdpAttachmentAllowed: false` are also rejected for ordinary browser
commands, so a normal queued tab request cannot accidentally open a
DevTools-attached browser for a CDP-sensitive site. Use the explicit
`requestServiceCdpFreeLaunch()` helper or the lower-level `cdp_free_launch`
service request action when the intended behavior is only to launch and track a
headed no-DevTools browser. A request that explicitly selects
`browserHost: "remote_headed"` may also carry the allocated display and RDP
route fields; the CDP-free launch preserves that hidden display, records the
remote-headed browser and view stream, and still omits every DevTools endpoint.
The access-plan decision includes
`decision.serviceRequest.cdpFreeAvailability` before launch so API, MCP, and
dashboard clients can see that only `cdp_free_launch` is currently available
for that lifecycle-only posture. `createServiceCdpFreeLaunchRequest()` accepts the
same access-plan response and converts its blocked tab recipe into that
lifecycle-only request. The `cdp_free_launch` response includes
`unsupportedCommands` so software can branch on the exact service-request
actions that still require CDP instead of inferring from prose. Use
`summarizeServiceCdpFreeLaunchAvailability()` or
`isServiceCdpFreeActionAvailable()` to convert that response into API, MCP, or
dashboard control availability. Use `requestServiceExternalByopAdopt()` or its
alias `adoptExternalByopBrowser()` when a registered `external_byop` profile
already has a caller-supplied Chrome DevTools endpoint and should become a
retained `attached_existing` browser/session/tab lane before the next access
plan. Run `pnpm test:service-external-byop-adopt-live` to validate that generic
adoption path against an isolated source Chrome and service daemon. When adding or
removing service request actions, update the Rust
`SERVICE_REQUEST_ACTIONS` list, the JSON schema enum, MCP `service_request`,
HTTP `/api/service/request`, and generated client files together; run
`pnpm test:service-api-mcp-parity`, `pnpm test:service-client-contract`, and
the targeted MCP and HTTP Rust action-parity tests before handoff. Service
request helpers accept `profileLeasePolicy: "reject"` or
`"wait"` plus `profileLeaseWaitTimeoutMs` for callers that want agent-browser to
keep a request queued for a profile lease rather than fail immediately. The
service request client smoke also verifies that `requestServiceTab()` preserves
`loginId` and `targetServiceId` in the payload before any browser-launching
request is sent. Use `pnpm test:service-client-contract`,
`pnpm test:service-client-types`, `pnpm test:service-client-exports`,
`pnpm test:service-request-client`, or `pnpm test:service-observability-client`
when only one client contract needs validation.

For read-side and service-configuration software clients, import
`@agent-browser/client/service-observability`. It exposes typed helpers for
`getServiceStatus`, `getServiceContracts`,
`getServiceBrowserCapabilityRegistry`, collection reads for profiles,
browsers, sessions, tabs, monitors, site policies, providers, and challenges,
`getServiceProfileAllocation`, `getServiceProfileReadiness`,
`getServiceProfileSeedingHandoff`, `updateServiceProfileSeedingHandoff`,
`summarizeServiceProfileReadiness`, `summarizeServiceProfileAllocationBrowserHealth`,
`summarizeServiceProfileAcquisition`,
`findServiceProfileForIdentity`,
`getServiceProfileForIdentity`, `lookupServiceProfile`, `getServiceAccessPlan`,
`summarizeServiceAccessPlanBrowserBuildSelection`,
`summarizeServiceAccessPlanMonitorRunDue`, `summarizeServiceBrowserPreferenceCommands`,
`summarizeServiceTraceAttention`, `summarizeServiceTraceDisplayAllocations`,
`createServiceTraceHandoff`, `createServiceIncidentHandoff`,
`acquireServiceLoginProfile`, `runServiceAccessPlanMonitorRunDue`,
`runServiceAccessPlanBrowserCapabilityPreflight`, `postServiceReconcile`,
upsert and delete helpers for profiles, sessions, site policies, providers,
and browser capability registry records,
`registerServiceLoginProfile` for the common login-identity profile recipe,
`registerExternalProfile` for explicit BYOP or observed external profile
registration with profile-origin and browser-compatibility evidence,
including optional freshness fields such as `readinessState`,
`readinessEvidence`, `lastVerifiedAt`, and `freshnessExpiresAt`,
`updateServiceProfileFreshness` for service-side bounded probe freshness updates through `POST /api/service/profiles/<id>/freshness`,
`createServiceProfileReadinessMonitor` and `upsertServiceProfileReadinessMonitor` for the standard
`profile_readiness` monitor recipe that keeps registered login profiles from silently aging out,
operator remedy helpers for job cancel, browser retry, and incident handling,
`getServiceJobs`, `getServiceJob`, `getServiceEvents`, `getServiceIncidents`,
`getServiceIncident`, `getServiceIncidentActivity`, and `getServiceTrace`.
Use `summarizeServiceTraceAttention()` on a `getServiceTrace()` response to
roll up required trace-context attention, operator-owned follow-up, service
labeling follow-up, reasons, suggested actions, messages, and affected
contexts without copying dashboard logic into software clients.
Use `summarizeServiceTraceDisplayAllocations()` on the same trace response to
roll up private, shared, and ambient remote-headed display allocation counts,
compact labels, unrecorded job ids, and affected contexts without reimplementing
dashboard trace grouping.
Use `createServiceTraceHandoff()` when a software client needs the same
copyable CLI command, HTTP path or URL, and MCP `service_trace` arguments that
the dashboard shows for one trace filter set.
Use `createServiceIncidentHandoff()` for the matching service incidents helper,
including incident detail and activity references when an incident id is known.
Declarations are generated from the matching service contract schemas.

Software clients should treat agent-browser as the profile broker. A client
such as CanvaCLI should call `getServiceAccessPlan()` for
`serviceName: "CanvaCLI"`, `agentName`, `taskName`, plus `loginId: "canva"` or
`targetServiceId: "canva"` before registering a profile. That helper uses HTTP
`GET /api/service/access-plan` to return the selected profile, readiness
summary, matching site policy, relevant providers and challenges, advisory
browser capability registry evidence for the planned browser build, and the
service-owned recommended action before a browser launch. Readiness summaries
and decisions are scoped to the requested target identities, so an unrelated
stale or unseeded login on the same profile does not block the requested site.
The decision also includes access-plan `decision.attention`, a UI-neutral
intervention summary with `required`, `owner`, `severity`, `reason`, `message`,
and `suggestedActions`.
The top-level `profileSelection` object reports `selected`, `rejected`, or
`not_found` with `effect: "no_effect"`. Positive browser-registry compatibility
outranks an equally suitable incompatible retained profile. An incompatible
explicit `runtimeProfile` is not substituted or copied into an executable
request; it reports `profile_compatibility_missing_or_blocked` and recommends a
compatible profile or throwaway browser.
Clients can use it for logs, prompts, dashboard chips, or popups, but
agent-browser does not prescribe the presentation.
Access-plan `decision.launchPosture.browserBuildSelection` explains why
`chromiumQ`, `stock_chrome`, or `cdp_free_headed` won before launch.
It includes the winning source, evidence source, explicit operator override
status, selected preference binding, profile compatibility summary, and
validation evidence summary so agents and software can audit browser routing
without launching Chrome.
Use `summarizeServiceAccessPlanBrowserBuildSelection()` when a software client
needs a compact routing audit string plus selected build, source, evidence
source, operator override, preference binding, profile compatibility, validation
evidence, and attention flags without copying nested access-plan parsing logic.
Use `agent-browser service browser-capability preflight --browser-build
chromiumQ --target-service-id canva --runtime-profile canva-default
--headed --service-name CanvaCLI --agent-name codex --task-name
openCanvaWorkspace` when an operator wants the actual launch-routing gate
before Chrome opens. The preflight uses the same host, executable, profile
compatibility, and validation evidence checks as guarded launches, returns the
exact pass or skip reason, and prints selected compatibility and validation
evidence IDs when a route passes. It evaluates effective configured service
state, and a manifest-derived default executable does not count as an explicit
operator override.
Launch routing applies a browser capability registry executable only when the
matching profile-compatibility rows are all acceptable and the matching
validation evidence includes a passed row with no failed or stale row for that
launch posture. Trace summaries include the applied compatibility and
validation evidence IDs.
When a software client may need a recurring fallback profile, prefer
`acquireServiceLoginProfile()` so the client asks for this plan first,
registers only if no profile is selected, optionally adds the retained
profile-readiness monitor, optionally runs due profile-readiness monitors when
`decision.monitorRunDue.recommendedBeforeUse` is true, returns
`monitorRunDueSummary` with the target freshness outcome, optionally runs the
access-plan browser-capability preflight when `runBrowserCapabilityPreflight`
is true, and uses the refreshed access plan for the tab request.
Use `summarizeServiceProfileAcquisition()` on the helper result when a client
needs compact log, trace, dashboard, or operator output for selected profile,
registration, due-monitor, browser-preflight, access-plan attention, and
CDP-free launch availability state.
Freshness updates preserve existing allocation, service aliases and access policy, including legacy records already selectable by access planning. Invalid freshness input returns `profile_freshness_invalid` with `no_effect`; inspect profiles and correct the request.

The decision includes `freshnessUpdate`, which names the selected profile,
target identities, HTTP route, MCP tool, and `updateServiceProfileFreshness`
client helper to use after a bounded auth probe reports current login state.
It also includes `postSeedingProbe`, a copyable post-close verification recipe
with the `verify-seeding` CLI command, freshness HTTP and MCP write path,
`runServiceAccessPlanPostSeedingProbe()` and `verifyServiceProfileSeeding()` helpers, and
`examples/service-client/post-seeding-probe.mjs` command. It also includes
`monitorRunDue`, a copyable due-monitor recipe for `POST
/api/service/monitors/run-due`, `browser_discover` administration metadata for `service_monitors_run_due`, CLI
`agent-browser service monitors run-due`, and
`runServiceAccessPlanMonitorRunDue()`. That helper returns the raw monitor
run response plus `accessPlanSummary`, which maps per-monitor results back to
the requested targets. It also includes
`serviceRequest`, a copyable service-owned tab request recipe for
`POST /api/service/request`, MCP `service_request`, and
`requestServiceTab()`. `serviceRequest.available` is true when the planned tab
request can be queued immediately. When manual seeding or challenge work must
finish first, `recommendedAfterManualAction` tells clients to reuse the same
identity request after the operator completes that step. The service request
schema accepts top-level `browserHost`, `viewStreamProvider`,
`controlInputProvider`, and `displayIsolation` routing hints. Access-plan
copied requests may also place the selected posture in `params` for
action-specific compatibility. The service
request client refuses to post an access-plan-backed tab request while manual profile
seeding is still required unless `allowManualAction: true` is supplied. Raw
HTTP and MCP callers get the same protection when they submit the copied
`serviceRequest.request`, because requests marked with both
`blockedByManualAction` and `manualSeedingRequired` require the same explicit
override.
When a client has run due profile-readiness monitors, pass
`monitorRunDueSummary` from `acquireServiceLoginProfile()` or
`runServiceAccessPlanMonitorRunDue().accessPlanSummary` into
`requestServiceTab()` or `requestServiceCdpFreeLaunch()`. The helpers refuse
browser work if the requested target is expired, still unverified, or has no
matching monitor evidence, and they preserve the summary in the submitted
service request so the HTTP or MCP guard can enforce the same decision. Use
`allowMonitorFreshnessRisk: true` only when the caller intentionally accepts
stale-auth risk.
Raw HTTP and MCP service requests get the same freshness guard when they submit
`monitorRunDueSummary`; requests are rejected for expired, unverified, or
missing target freshness evidence unless `allowMonitorFreshnessRisk: true` is
supplied.
When the copied tab request carries `requiresCdpFree: true` and
`cdpAttachmentAllowed: false`, the HTTP, MCP, and service-client request paths
refuse that CDP-backed tab request. The first non-CDP service action is
`cdp_free_launch`, which starts a headed Chrome process without DevTools,
records the browser PID, profile, session ownership, and lease state, and
returns unsupported CDP operations and command names explicitly. For manual
login through a managed hidden desktop, pass `browserHost: "remote_headed"`
with the preflighted display and route metadata; the retained browser record
and RDP stream stay bound to that surface without enabling CDP. Software clients can use
`requestServiceCdpFreeLaunch({ accessPlan, url })` instead of manually copying
the service request fields, or read
`accessPlan.decision.serviceRequest.cdpFreeAvailability` when they need the
same availability decision before launch. After launch, call
`summarizeServiceCdpFreeLaunchAvailability(response.data)` before rendering or
enabling follow-up controls.
Access-plan responses echo `agentName` and `taskName` in `query` and report
`namingWarnings` plus `hasNamingWarning` in both `query` and `decision` when
the caller omits `serviceName`, `agentName`, or `taskName`.
The decision also separates auth providers from challenge-capable providers,
reports the challenge strategy, and lists any missing provider capabilities
such as `captcha_solve`, `sms_code`, or `human_approval`. It also reports
`interactionRisk` and a `pacing` block derived from the site policy rate limits
so clients can explain headed, human-like, jittered, or single-session behavior
before creating browser pressure. The `launchPosture` block resolves the
browser host from site policy, profile default, or the service default, and
explains whether the plan is headed, remote-view capable, or requires detached
first-login seeding. It also reports `browserBuild`, `browserBuildSource`,
`requiresCdpFree`, and `cdpAttachmentAllowed`, so agents and software clients
can distinguish stock Chrome, stealth CDP Chromium, and CDP-free headed posture
before opening a browser. Access-plan tab requests for headed site policies
include `params.headless=false` and `params.browserHost` so service clients do
not accidentally launch true headless Chrome or discard the host selected by a
site policy. A copied `remote_headed` request is actionable in the daemon: on
Linux it starts a hidden Xvfb-backed headed browser by default,
keeps CDP control available, and records a view stream entry for dashboard or
operator surfaces. Treat that private display as the default browser isolation
boundary. Supplying `AGENT_BROWSER_REMOTE_HEADED_DISPLAY` intentionally moves
the browser into a shared display pool where focus and window state must be
coordinated by the service queue. The shipped Canva
site policy recommends `cdp_free_headed` by default because some Canva sessions
can fail before the page loads when DevTools is attached. The shipped UPS site
policy recommends `chromiumQ` with a remote-view-capable headed host
because live testing on 2026-05-17 showed true headless stealth Chromium failed
UPS tracking navigation while headed stealth Chromium loaded the tracking page.
When manual seeding is required, `seedingHandoff.operatorIntervention` is the
canonical user-feedback contract. It carries the intervention state, severity,
default channels for API, MCP, and dashboard clients, optional desktop,
webhook, and agent notification channels, completion signals, whether the
profile lease remains blocked, and the safe or dangerous actions clients may
render. `seedingHandoff.lifecycle` records the persisted CDP-free seeding
state, and `updateServiceProfileSeedingHandoff()` moves it through detached
launch, waiting for close, declared complete, closed but unverified, verified
fresh, failed, or abandoned states. Non-attachable `runtime login` records the
seeding browser PID when the runtime profile maps to a known manual-seeding
target, and later runtime or service reads mark the handoff closed but
unverified once that PID exits. After a bounded post-close auth probe,
`updateServiceProfileFreshness()` advances the matching handoff to
`verification_pending` for inconclusive or non-fresh evidence, or `fresh` when
the probe reports usable authenticated state. A desktop popup is an optional
notification provider, not the primary control plane.
Operators can record that probe result without hand-building JSON:

```bash
agent-browser service profiles google-work verify-seeding google --state fresh --evidence post_seeding_auth_probe_cookie_present
```

Pass `--account-id <id>` or `--account-ids <id,id>` on the same command when
the verified profile should be selectable for a specific user, tenant, or
account label. The write updates the profile's `accountIds` alongside
`targetServiceIds`, `authenticatedServiceIds`, and `targetReadiness`, so later
access-plan and service-request calls can request either the authenticated site
or the more specific account identity without scraping browser secrets.

Software clients can use the copyable `examples/service-client/post-seeding-probe.mjs`
recipe for the same post-close path. It requests one queued service-owned tab
for the seeded identity, reads URL and title through bounded service requests,
checks optional expected URL or title fragments, then calls
`verifyServiceProfileSeeding()` so the closed handoff becomes `fresh` or
`verification_pending` through the serialized service-state mutator. It first
performs a no-launch profile lookup and refuses the run when the broker-selected
profile does not match the profile being verified.

When no local site policy exists, agent-browser applies shipped defaults for
Canva, UPS, Google Sheets, Google, Gmail, and Microsoft login identities. Local persisted or configured
policies with the same IDs override those defaults. `sitePolicySource` reports
whether the selected policy came from config, persisted state, or a built-in default, how
it matched the request, and whether it is overrideable.
Then the client should request the tab by the same identity through `requestServiceTab()` or
`POST /api/service/request`. `lookupServiceProfile()` remains useful for the narrower profile-only decision and uses HTTP
`GET /api/service/profiles/lookup` so agent-browser applies the same server-side
selector used for service launches without returning the full profile
collection. Its `selectedProfileMatch` reports the selector reason, matched
profile field, and matched identity. `getServiceProfileForIdentity()` remains
as the older descriptive alias for the same route. Only call
`registerServiceLoginProfile()` when
agent-browser has no suitable managed profile, readiness reports
`needs_manual_seeding`, the operator wants a separate account lane, or the
client is explicitly bringing its own profile.
New profiles that need Google sign-on, Chrome sync, passkeys, or browser
plugin setup must be seeded in headed Chrome before CDP is attached. Do not use
`--attachable`, a remote debugging port, or any DevTools/CDP attachment for the
first Google sign-in. Register the profile as unauthenticated, prefer
`keyring: "basic_password_store"`, launch
`agent-browser --runtime-profile <name> runtime login https://accounts.google.com`,
let the operator complete sign-in, sync, passkey, and extension setup, then
close Chrome. Future service-owned requests can attach after that manual phase.
Structured `targetReadiness` rows expose this requirement with
`seedingMode: "detached_headed_no_cdp"`,
`cdpAttachmentAllowedDuringSeeding: false`,
`preferredKeyring: "basic_password_store"`, and setup scopes for sign-in,
Chrome sync, passkeys, and browser plugins.
When a software client has just completed a bounded auth probe, it can pass
`readinessState: "fresh"`, `readinessEvidence`, `lastVerifiedAt`, and
`freshnessExpiresAt` to the same helper so agent-browser records target
freshness without forcing the caller to hand-build a full profile record.
Explicit `targetReadiness` rows may also be supplied and override generated
rows for matching target identities.
For an already registered profile, use `updateServiceProfileFreshness()` instead:
it posts to the service-side freshness mutation endpoint, which merges the new
readiness row under the serialized service-state mutator, preserves unrelated profile fields, and updates
`authenticatedServiceIds` so stale or blocked targets stop looking fresh. When
the target has a closed but unverified seeding handoff, the same update records
the post-close probe result by moving that lifecycle to `verification_pending`
or `fresh`. Software clients can use `verifyServiceProfileSeeding()` as the
purpose-built wrapper when the update specifically records post-seeding probe
evidence.

```ts
import { requestServiceTab } from '@agent-browser/client/service-request';
import {
  acquireServiceLoginProfile,
} from '@agent-browser/client/service-observability';

const baseUrl = `http://127.0.0.1:${streamPort}`;
const serviceName = 'CanvaCLI';
const loginId = 'canva';

const { accessPlan } = await acquireServiceLoginProfile({
  baseUrl,
  serviceName,
  agentName: 'canva-cli-agent',
  taskName: 'openCanvaWorkspace',
  loginId,
  targetServiceId: loginId,
  registerProfileId: 'canva-default',
  registerAuthenticated: false,
  registerReadinessMonitor: true,
  runDueReadinessMonitor: true,
  runBrowserCapabilityPreflight: true,
});

const tab = await requestServiceTab({
  baseUrl,
  accessPlan,
  loginId,
  url: 'https://www.canva.com/',
  jobTimeoutMs: 30000,
});
```

If `accessPlan.readinessSummary.needsManualSeeding` is true, show the returned
`seedingHandoff` command, setup URL, operator steps, warnings, lifecycle, and
recommended actions to the operator before expecting authenticated automation to succeed
for the requested identity. `requestServiceTab({ accessPlan })` refuses this
state by default, so clients should retry the same identity request after
seeding or pass `allowManualAction: true` only for an intentional override. The
same marker fields are accepted in raw HTTP and MCP requests only with that
override, preventing hand-built callers from bypassing the access-plan guard. Use
`lookupServiceProfile()` only when the caller needs the narrower profile-only
selector response; it also includes `seedingHandoff` when profile readiness
requires manual seeding.

Direct profile selection is an override. Use it when an operator knows the
desired login state lives in a specific managed runtime profile, or when a
client explicitly brings its own profile directory and accepts responsibility
for that browser identity. Otherwise, let agent-browser coordinate profile
choice, profile lease waiting, browser reuse, and queued control requests.

See `examples/service-client/` for copyable workflows. `service-request-trace.mjs`
asks for an access plan, requests a service tab, reads the matching trace,
prints copyable trace and incident handoffs with `createServiceTraceHandoff()`
and `createServiceIncidentHandoff()`, and can demonstrate known queued-job
cancellation with `cancelServiceJob`. `broker-bridge.mjs` is the generic
migration bridge for software clients: it reads an access plan, calls
`requestServiceTabFromAccessPlan()`, extracts the service tab handle, uses
`attachServiceTabCdp()`, `evaluateServiceTab()`,
`getServiceTabDiagnostics()`, and then detaches without provider-specific
selectors or private profile data. It can optionally register an explicit BYOP
profile with `registerExternalProfile()`. `composed-workflow.mjs` extends that
bridge into a full generic routine: access plan, service-owned tab, attach,
identity or account probe, UI recipe, capped network capture, upload and
download transfer, compact diagnostics, and detach. Its probe, UI, network, and
file-transfer recipes are intentionally caller-owned data so a client can
provide website-specific selectors, text expectations, or extraction
instructions without adding provider-specific logic to agent-browser. Run
`pnpm test:service-client-example` to validate the no-launch broker-first
example contract plus the example dry-run modes, and run
`pnpm test:service-composed-workflow-live` to prove the composed workflow
against an isolated daemon and generic local HTML fixture.

A missing download event leaves the outcome uncertain. Agent Browser checks
queued events for the original frame and download ID even if the click times out.
If it cannot confirm delivery, `retry_download_with_warning` lets you retry
immediately. A copy may already exist in the browser's Downloads list or at the
requested destination. These checks are optional. Use a new filename if needed.
For a combined transfer, send only the download on retry so the upload runs once.
Missing or canceled events retain `failure.axis=unknown`. Only explicit target
or source identity failures use `lifecycle_owner`.

Browser-mode downloads (`captureMode: "browser"`) preserve existing context
settings. Capture enables its own event subscription through a temporary empty
context, which is disposed before the click. It matches the authorized frame and
download GUID, then copies the reported completed file into the allowlisted
output directory. On Linux, the source is resolved through the verified browser
process's mount namespace. Directory aliases are resolved in that browser
namespace, including links into Windows mounts; a symlink as the completed file
itself is refused. Source files remain intact and existing destinations
are never overwritten. Newly owned Chrome launches use the configured download
path or a stable `agent-browser-downloads` directory inside the profile.
Subscription, identity and artifact failures retain specific error codes and
trace guidance; inspect the outcome before retrying a potentially completed click.

A failed file-transfer recipe reports `success: false` even when transport
succeeded. Its response preserves `data.failedPhase`, `data.error` and trace
context; the job and terminal event carry the same failure outcome. Inspect the
returned effect state and retry guidance before repeating a click or upload.

The main `service-request-trace.mjs` example is the generic integration path
for non-Canva software clients: pass `--register-profile-id` and
`--register-readiness-monitor` when the service needs a recurring managed
profile. The example uses `acquireServiceLoginProfile()` to ask for the access
plan first, register the profile only when no selected profile exists, add the
retained freshness monitor for that fallback profile, optionally run due
profile-readiness monitors, refresh the access plan, and submit the planned tab
request. Its output includes `profileAcquisitionSummary.monitorRunDueRan`,
`profileAcquisitionSummary.browserCapabilityPreflightRan`,
`profileAcquisitionSummary.cdpFreeAvailability`,
`browserBuildSelectionSummary`, `initialRecommendedAction`,
`refreshedRecommendedAction`, monitor-run target freshness summary fields,
browser-capability preflight outcome fields, and latest trace job
`controlPlaneMode` plus `lifecycleOnly` values so callers can see whether
access-plan freshness work changed the recommendation before browser control
begins and whether the retained job was CDP-backed or lifecycle-only. It also
prints a `handoff` object with CLI, HTTP, and MCP references for the matching
trace and incident context.
That dry run also covers `managed-profile-flow.mjs`, a CanvaCLI-style
profile-broker recipe that uses the no-launch profile planning surfaces to
ask agent-browser for an access plan, inspect readiness and the service-owned
decision, register a managed login profile only when agent-browser has no
suitable one, optionally run access-plan-recommended due profile-readiness
monitors with `--run-due-readiness-monitor`, refresh the access plan,
optionally run the no-launch browser-capability gate with
`--run-browser-capability-preflight`, and pass
the final response to `requestServiceTab()` or `requestServiceCdpFreeLaunch()`
when the selected site policy requires CDP-free operation. It can also post bounded
auth-probe evidence through `updateServiceProfileFreshness()` for an existing
managed profile. When the recipe registers a profile, it can
also call `upsertServiceProfileReadinessMonitor()` so the service periodically
checks retained freshness and surfaces stale profile auth through access-plan
`monitorFindings`. Access plans include `monitorFindings` so a client can see
active `profile_readiness` monitor incidents before requesting browser control.
They also report due or never-checked matching profile-readiness monitors
through `profileReadinessProbeDue`, `profileReadinessDueMonitorIds`, and
`profileReadinessNeverCheckedMonitorIds`; when those are present the service
decision recommends `run_due_profile_readiness_monitor` and includes
`decision.monitorRunDue`, a copyable HTTP, MCP, CLI, and
`runServiceAccessPlanMonitorRunDue()` recipe for running due monitors through
the serialized service worker before trusting the profile for authenticated
work. The helper summarizes whether the requested target is fresh, expired, or
still unverified from the returned per-monitor results.
The browser-capability preflight path summarizes whether the planned executable,
host, profile compatibility, and validation evidence gates would allow the
service to apply the preferred browser route before any Chrome process starts.
Its output includes `profileAcquisitionSummary`, `browserBuildSelectionSummary`,
`readinessSummary.needsManualSeeding`, target service IDs, recommended actions,
`cdpFreeAvailability` for the pre-launch headed no-DevTools branching decision,
and `seedingHandoff` when readiness says an operator must seed the profile. Run
`pnpm test:service-client-managed-profile-flow` for the no-launch mock smoke
that proves an existing managed profile is selected without registering a new
one and can run due monitors before browser work. Run
`pnpm test:service-client-managed-profile-flow-live` when you need a live
isolated daemon and browser smoke for that same due-monitor path. The
`post-seeding-probe.mjs` example covers the next step after the
operator closes the detached seeding browser: open a service-owned verification
tab, collect bounded URL and title evidence, and persist that evidence with
`verifyServiceProfileSeeding()`. Software clients that already have an access
plan can call `runServiceAccessPlanPostSeedingProbe()` to run the discovered
`decision.postSeedingProbe` recipe directly. Run
`pnpm test:service-client-post-seeding-probe-live` to validate that recipe
against an isolated daemon and temporary profile. Run `pnpm test:service-access-plan-no-launch` when changing the access-plan
surface; it verifies HTTP `/api/service/access-plan`, MCP
`agent-browser://access-plan`, and `getServiceAccessPlan()` agree on the same
seeded no-launch recommendation, including caller label warnings and advisory
`browserCapabilityEvidence`, without
creating browsers or browser-launching jobs. Run
`pnpm test:service-request-live` when changing the planned tab-request
handoff; it verifies an access-plan response can be passed into
`requestServiceTab()` against an isolated daemon and real browser session. Run
`pnpm test:service-client-example-live` to validate the main trace
example against a real isolated daemon and browser session.

For MCP clients, run `agent-browser mcp serve`. The default catalog exposes the thirteen task workflow tools described above, including `browser_open`, `browser_tab`, `browser_handoff`, `browser_continue` and task-scoped page actions. Resource discovery and reads remain available without launching a browser. Read `agent-browser://operating-guide` for the current workflow and `agent-browser://contracts` for retained service contracts.

The equivalent MCP `tools/call` payload uses the same intent fields:

```json
{"name":"browser_open","arguments":{"profile":"editorial","taskKey":"review","url":"https://example.com"}}
{"name":"browser_tab","arguments":{"taskId":"<task-id>","operation":"new","tabKey":"notes","url":"https://example.com/notes"}}
{"name":"browser_discover","arguments":{"category":"browser","operation":"press"}}
{"name":"browser_command","arguments":{"taskId":"<task-id>","action":"press","params":{"key":"Enter"}}}
{"name":"browser_discover","arguments":{"category":"diagnostics","operation":"service_incidents"}}
```
<details>
<summary>Advanced adapter and HTTP reference</summary>

These adapter identifiers describe retained implementation and HTTP contracts.
Use the thirteen workflow tools for MCP calls and browser_discover for selected
operation metadata; this table does not add callable MCP tools.

<table>
  <thead>
    <tr>
      <th>Adapter identifier</th>
      <th>Method</th>
      <th>HTTP route</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><code>browser_get_url</code></td>
      <td>GET</td>
      <td><code>/api/browser/url</code></td>
    </tr>
    <tr>
      <td><code>browser_get_title</code></td>
      <td>GET</td>
      <td><code>/api/browser/title</code></td>
    </tr>
    <tr>
      <td><code>browser_tabs</code></td>
      <td>GET</td>
      <td><code>/api/browser/tabs</code></td>
    </tr>
    <tr>
      <td><code>browser_navigate</code></td>
      <td>POST</td>
      <td><code>/api/browser/navigate</code></td>
    </tr>
    <tr>
      <td><code>browser_back</code></td>
      <td>POST</td>
      <td><code>/api/browser/back</code></td>
    </tr>
    <tr>
      <td><code>browser_forward</code></td>
      <td>POST</td>
      <td><code>/api/browser/forward</code></td>
    </tr>
    <tr>
      <td><code>browser_reload</code></td>
      <td>POST</td>
      <td><code>/api/browser/reload</code></td>
    </tr>
    <tr>
      <td><code>browser_tab_new</code></td>
      <td>POST</td>
      <td><code>/api/browser/new-tab</code></td>
    </tr>
    <tr>
      <td><code>browser_tab_switch</code></td>
      <td>POST</td>
      <td><code>/api/browser/switch-tab</code></td>
    </tr>
    <tr>
      <td><code>browser_tab_close</code></td>
      <td>POST</td>
      <td><code>/api/browser/close-tab</code></td>
    </tr>
    <tr>
      <td><code>browser_viewport</code></td>
      <td>POST</td>
      <td><code>/api/browser/viewport</code></td>
    </tr>
    <tr>
      <td><code>browser_user_agent</code></td>
      <td>POST</td>
      <td><code>/api/browser/user-agent</code></td>
    </tr>
    <tr>
      <td><code>browser_media</code></td>
      <td>POST</td>
      <td><code>/api/browser/media</code></td>
    </tr>
    <tr>
      <td><code>browser_timezone</code></td>
      <td>POST</td>
      <td><code>/api/browser/timezone</code></td>
    </tr>
    <tr>
      <td><code>browser_locale</code></td>
      <td>POST</td>
      <td><code>/api/browser/locale</code></td>
    </tr>
    <tr>
      <td><code>browser_geolocation</code></td>
      <td>POST</td>
      <td><code>/api/browser/geolocation</code></td>
    </tr>
    <tr>
      <td><code>browser_permissions</code></td>
      <td>POST</td>
      <td><code>/api/browser/permissions</code></td>
    </tr>
    <tr>
      <td><code>browser_cookies_get</code></td>
      <td>POST</td>
      <td><code>/api/browser/cookies/get</code></td>
    </tr>
    <tr>
      <td><code>browser_cookies_set</code></td>
      <td>POST</td>
      <td><code>/api/browser/cookies/set</code></td>
    </tr>
    <tr>
      <td><code>browser_cookies_clear</code></td>
      <td>POST</td>
      <td><code>/api/browser/cookies/clear</code></td>
    </tr>
    <tr>
      <td><code>browser_storage_get</code></td>
      <td>POST</td>
      <td><code>/api/browser/storage/get</code></td>
    </tr>
    <tr>
      <td><code>browser_storage_set</code></td>
      <td>POST</td>
      <td><code>/api/browser/storage/set</code></td>
    </tr>
    <tr>
      <td><code>browser_storage_clear</code></td>
      <td>POST</td>
      <td><code>/api/browser/storage/clear</code></td>
    </tr>
    <tr>
      <td><code>browser_console</code></td>
      <td>POST</td>
      <td><code>/api/browser/console</code></td>
    </tr>
    <tr>
      <td><code>browser_errors</code></td>
      <td>POST</td>
      <td><code>/api/browser/errors</code></td>
    </tr>
    <tr>
      <td><code>browser_set_content</code></td>
      <td>POST</td>
      <td><code>/api/browser/set-content</code></td>
    </tr>
    <tr>
      <td><code>browser_headers</code></td>
      <td>POST</td>
      <td><code>/api/browser/headers</code></td>
    </tr>
    <tr>
      <td><code>browser_offline</code></td>
      <td>POST</td>
      <td><code>/api/browser/offline</code></td>
    </tr>
    <tr>
      <td><code>browser_dialog</code></td>
      <td>POST</td>
      <td><code>/api/browser/dialog</code></td>
    </tr>
    <tr>
      <td><code>browser_clipboard</code></td>
      <td>POST</td>
      <td><code>/api/browser/clipboard</code></td>
    </tr>
    <tr>
      <td><code>browser_upload</code></td>
      <td>POST</td>
      <td><code>/api/browser/upload</code></td>
    </tr>
    <tr>
      <td><code>browser_download</code></td>
      <td>POST</td>
      <td><code>/api/browser/download</code></td>
    </tr>
    <tr>
      <td><code>browser_wait_for_download</code></td>
      <td>POST</td>
      <td><code>/api/browser/wait-for-download</code></td>
    </tr>
    <tr>
      <td><code>browser_pdf</code></td>
      <td>POST</td>
      <td><code>/api/browser/pdf</code></td>
    </tr>
    <tr>
      <td><code>browser_response_body</code></td>
      <td>POST</td>
      <td><code>/api/browser/response-body</code></td>
    </tr>
    <tr>
      <td><code>browser_har_start</code></td>
      <td>POST</td>
      <td><code>/api/browser/har/start</code></td>
    </tr>
    <tr>
      <td><code>browser_har_stop</code></td>
      <td>POST</td>
      <td><code>/api/browser/har/stop</code></td>
    </tr>
    <tr>
      <td><code>browser_route</code></td>
      <td>POST</td>
      <td><code>/api/browser/route</code></td>
    </tr>
    <tr>
      <td><code>browser_unroute</code></td>
      <td>POST</td>
      <td><code>/api/browser/unroute</code></td>
    </tr>
    <tr>
      <td><code>browser_requests</code></td>
      <td>POST</td>
      <td><code>/api/browser/requests</code></td>
    </tr>
    <tr>
      <td><code>browser_request_detail</code></td>
      <td>POST</td>
      <td><code>/api/browser/request-detail</code></td>
    </tr>
    <tr>
      <td><code>browser_snapshot</code></td>
      <td>POST</td>
      <td><code>/api/browser/snapshot</code></td>
    </tr>
    <tr>
      <td><code>browser_screenshot</code></td>
      <td>POST</td>
      <td><code>/api/browser/screenshot</code></td>
    </tr>
    <tr>
      <td><code>browser_click</code></td>
      <td>POST</td>
      <td><code>/api/browser/click</code></td>
    </tr>
    <tr>
      <td><code>browser_fill</code></td>
      <td>POST</td>
      <td><code>/api/browser/fill</code></td>
    </tr>
    <tr>
      <td><code>browser_wait</code></td>
      <td>POST</td>
      <td><code>/api/browser/wait</code></td>
    </tr>
    <tr>
      <td><code>browser_type</code></td>
      <td>POST</td>
      <td><code>/api/browser/type</code></td>
    </tr>
    <tr>
      <td><code>browser_press</code></td>
      <td>POST</td>
      <td><code>/api/browser/press</code></td>
    </tr>
    <tr>
      <td><code>browser_hover</code></td>
      <td>POST</td>
      <td><code>/api/browser/hover</code></td>
    </tr>
    <tr>
      <td><code>browser_select</code></td>
      <td>POST</td>
      <td><code>/api/browser/select</code></td>
    </tr>
    <tr>
      <td><code>browser_get_text</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-text</code></td>
    </tr>
    <tr>
      <td><code>browser_get_value</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-value</code></td>
    </tr>
    <tr>
      <td><code>browser_is_visible</code></td>
      <td>POST</td>
      <td><code>/api/browser/is-visible</code></td>
    </tr>
    <tr>
      <td><code>browser_get_attribute</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-attribute</code></td>
    </tr>
    <tr>
      <td><code>browser_get_html</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-html</code></td>
    </tr>
    <tr>
      <td><code>browser_get_styles</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-styles</code></td>
    </tr>
    <tr>
      <td><code>browser_count</code></td>
      <td>POST</td>
      <td><code>/api/browser/count</code></td>
    </tr>
    <tr>
      <td><code>browser_get_box</code></td>
      <td>POST</td>
      <td><code>/api/browser/get-box</code></td>
    </tr>
    <tr>
      <td><code>browser_is_enabled</code></td>
      <td>POST</td>
      <td><code>/api/browser/is-enabled</code></td>
    </tr>
    <tr>
      <td><code>browser_is_checked</code></td>
      <td>POST</td>
      <td><code>/api/browser/is-checked</code></td>
    </tr>
    <tr>
      <td><code>browser_check</code></td>
      <td>POST</td>
      <td><code>/api/browser/check</code></td>
    </tr>
    <tr>
      <td><code>browser_uncheck</code></td>
      <td>POST</td>
      <td><code>/api/browser/uncheck</code></td>
    </tr>
    <tr>
      <td><code>browser_scroll</code></td>
      <td>POST</td>
      <td><code>/api/browser/scroll</code></td>
    </tr>
    <tr>
      <td><code>browser_scroll_into_view</code></td>
      <td>POST</td>
      <td><code>/api/browser/scroll-into-view</code></td>
    </tr>
    <tr>
      <td><code>browser_focus</code></td>
      <td>POST</td>
      <td><code>/api/browser/focus</code></td>
    </tr>
    <tr>
      <td><code>browser_clear</code></td>
      <td>POST</td>
      <td><code>/api/browser/clear</code></td>
    </tr>
    <tr>
      <td><code>service_access_plan</code></td>
      <td>GET</td>
      <td><code>/api/service/access-plan</code></td>
    </tr>
    <tr>
      <td><code>service_request</code></td>
      <td>POST</td>
      <td><code>/api/service/request</code></td>
    </tr>
    <tr>
      <td><code>service_job_cancel</code></td>
      <td>POST</td>
      <td><code>/api/service/jobs/&lt;id&gt;/cancel</code></td>
    </tr>
    <tr>
      <td><code>service_browser_retry</code></td>
      <td>POST</td>
      <td><code>/api/service/browsers/&lt;id&gt;/retry</code></td>
    </tr>
    <tr>
      <td><code>service_incidents</code></td>
      <td>GET</td>
      <td><code>/api/service/incidents</code></td>
    </tr>
    <tr>
      <td><code>service_trace</code></td>
      <td>GET</td>
      <td><code>/api/service/trace</code></td>
    </tr>
    <tr>
      <td><code>service_remedies_apply</code></td>
      <td>POST</td>
      <td><code>/api/service/remedies/apply</code></td>
    </tr>
    <tr>
      <td><code>service_profile_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/profiles/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_profile_freshness_update</code></td>
      <td>POST</td>
      <td><code>/api/service/profiles/&lt;id&gt;/freshness</code></td>
    </tr>
    <tr>
      <td><code>service_profile_seeding_handoff_update</code></td>
      <td>POST</td>
      <td><code>/api/service/profiles/&lt;id&gt;/seeding-handoff</code></td>
    </tr>
    <tr>
      <td><code>service_profile_delete</code></td>
      <td>DELETE</td>
      <td><code>/api/service/profiles/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_session_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/sessions/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_session_delete</code></td>
      <td>DELETE</td>
      <td><code>/api/service/sessions/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_site_policy_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/site-policies/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_site_policy_delete</code></td>
      <td>DELETE</td>
      <td><code>/api/service/site-policies/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_delete</code></td>
      <td>DELETE</td>
      <td><code>/api/service/monitors/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_monitors_run_due</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/run-due</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_pause</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/&lt;id&gt;/pause</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_resume</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/&lt;id&gt;/resume</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_reset_failures</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/&lt;id&gt;/reset-failures</code></td>
    </tr>
    <tr>
      <td><code>service_monitor_triage</code></td>
      <td>POST</td>
      <td><code>/api/service/monitors/&lt;id&gt;/triage</code></td>
    </tr>
    <tr>
      <td><code>service_provider_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/providers/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_provider_delete</code></td>
      <td>DELETE</td>
      <td><code>/api/service/providers/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_browser_capability_registry_upsert</code></td>
      <td>POST</td>
      <td><code>/api/service/browser-capability-registry/&lt;collection&gt;/&lt;id&gt;</code></td>
    </tr>
    <tr>
      <td><code>service_browser_capability_preflight</code></td>
      <td>GET</td>
      <td><code>/api/service/browser-capability/preflight</code></td>
    </tr>
  </tbody>
</table>
</details>

Retained resource templates include `agent-browser://incidents/{incident_id}/activity`
and `agent-browser://profiles/{profile_id}/allocation`.


Run `pnpm test:service-shutdown-health-live` to validate that a polite browser shutdown failure leaves the persisted service browser record `degraded` after the owned Chrome process is force-killed.

Use `browser_discover` with category `browser` and one operation for page argument metadata, then call `browser_command` with the same `taskId`, selected `action` and `params`. Diagnostics and administration discovery return supported CLI/API entry points. Those operation identifiers are metadata, not additional callable MCP tools.

Use `browser_tab` for owned task tabs and a stable `tabKey` for creation retries. A close rejects a selection changed before execution; refresh and select the intended tab again.

```json
{"name":"browser_navigate","arguments":{"url":"https://example.com","waitUntil":"load","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_requests","arguments":{"filter":"/api","method":"GET","status":"2xx","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_request_detail","arguments":{"requestId":"<request-id>","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_headers","arguments":{"headers":{"Authorization":"Bearer <token>"},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_offline","arguments":{"offline":false,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_cookies_get","arguments":{"urls":["https://example.com"],"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_cookies_set","arguments":{"name":"session","value":"abc","url":"https://example.com","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_storage_set","arguments":{"type":"local","key":"token","value":"abc","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_storage_get","arguments":{"type":"local","key":"token","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_user_agent","arguments":{"userAgent":"AgentBrowserBot/1.0","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_viewport","arguments":{"width":1280,"height":720,"deviceScaleFactor":1,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_geolocation","arguments":{"latitude":41.8781,"longitude":-87.6298,"accuracy":10,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_permissions","arguments":{"permissions":["geolocation"],"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_timezone","arguments":{"timezoneId":"America/Chicago","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_locale","arguments":{"locale":"en-US","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_media","arguments":{"media":"screen","colorScheme":"light","reducedMotion":"no-preference","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_dialog","arguments":{"response":"status","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_upload","arguments":{"selector":"#file","files":["/tmp/file.txt"],"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_download","arguments":{"selector":"#download","path":"/tmp/download.txt","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_wait_for_download","arguments":{"path":"/tmp/download.txt","timeoutMs":5000,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_har_start","arguments":{"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_har_stop","arguments":{"path":"/tmp/capture.har","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_route","arguments":{"url":"**/api/*","response":{"status":200,"body":"{}","contentType":"application/json"},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_unroute","arguments":{"url":"**/api/*","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_console","arguments":{"clear":true,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_errors","arguments":{"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_pdf","arguments":{"path":"/tmp/page.pdf","printBackground":true,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_response_body","arguments":{"url":"/api/data","timeoutMs":5000,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_clipboard","arguments":{"operation":"write","text":"copied text","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_reload","arguments":{"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_tab_new","arguments":{"url":"https://example.com","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_tab_switch","arguments":{"index":0,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_tab_close","arguments":{"index":1,"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_set_content","arguments":{"html":"<main>Ready</main>","serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_command","arguments":{"action":"navigate","params":{"url":"https://example.com","waitUntil":"load"},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_command","arguments":{"action":"headers","params":{"headers":{"Authorization":"Bearer <token>"}},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_command","arguments":{"action":"offline","params":{"offline":false},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_command","arguments":{"action":"requests","params":{"filter":"/api","method":"GET","status":"2xx"},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
{"name":"browser_command","arguments":{"action":"request_detail","params":{"requestId":"<request-id>"},"serviceName":"JournalDownloader","taskName":"probeACSwebsite"}}
```

Service browser-health reconciliation runs in the daemon background every 60000 ms by default. Set `service.reconcileIntervalMs`, `--service-reconcile-interval <ms>`, or `AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS` to change the interval. Use `0` to disable it.

Due active service monitors are enqueued through the same service worker every 60000 ms by default. Set `service.monitorIntervalMs`, `--service-monitor-interval <ms>`, or `AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS` to change the interval. Use `0` to disable it. Use `service monitors run-due`, `POST /api/service/monitors/run-due`, `browser_discover` administration metadata for `service_monitors_run_due`, or `runDueServiceMonitors()` to check due active monitors immediately.

Service control jobs use a 900000 ms worker deadline by default. Set `service.jobTimeoutMs`, `--service-job-timeout <ms>`, or `AGENT_BROWSER_SERVICE_JOB_TIMEOUT_MS` to choose another deadline. A zero or absent configured value selects the built-in default. For one ordinary CLI command, pass `--job-timeout-ms <ms>` so the daemon cancels that job and releases its serialized queue before any longer caller-side subprocess deadline expires.

Service State prepared mutations are serialized across runtime-host processes
from authoritative load through durable commit. A selected and fallback host
can therefore coexist during an upgrade without producing a stale-revision
failure. If a known long-running state commit needs a larger contention budget,
pass `--service-state-lock-timeout-ms <ms>` on that command. This operator
override changes only the wait budget, is capped at five minutes, and does not
overwrite stale state or weaken browser, profile, lifecycle, route, or effect
authority. When the command creates a Service job, its retained result records
the requested `serviceStateLockTimeoutMs` value for audit.

Browser recovery defaults to 3 relaunch attempts, 1000 ms base backoff, and 30000 ms max backoff before marking a browser `faulted`. Set `service.recoveryRetryBudget`, `service.recoveryBaseBackoffMs`, and `service.recoveryMaxBackoffMs`, pass the matching `--service-recovery-*` flags, or use the `AGENT_BROWSER_SERVICE_RECOVERY_*` environment variables to tune this for a service host. Recovery-started trace events include `details.policySource.retryBudget`, `details.policySource.baseBackoffMs`, and `details.policySource.maxBackoffMs` so clients can audit whether each active value came from defaults, config, environment, or CLI flags.

### WebSocket Protocol

Connect to `ws://localhost:9223` to receive frames and send input:

**Receive frames:**

```json
{
  "type": "frame",
  "data": "<base64-encoded-jpeg>",
  "metadata": {
    "deviceWidth": 1280,
    "deviceHeight": 720,
    "pageScaleFactor": 1,
    "offsetTop": 0,
    "scrollOffsetX": 0,
    "scrollOffsetY": 0
  }
}
```

**Send mouse events:**

```json
{
  "type": "input_mouse",
  "eventType": "mousePressed",
  "x": 100,
  "y": 200,
  "button": "left",
  "clickCount": 1
}
```

**Send keyboard events:**

```json
{
  "type": "input_keyboard",
  "eventType": "keyDown",
  "key": "Enter",
  "code": "Enter"
}
```

**Send touch events:**

```json
{
  "type": "input_touch",
  "eventType": "touchStart",
  "touchPoints": [{ "x": 100, "y": 200 }]
}
```

## Architecture

agent-browser uses a client and runtime-host architecture:

1. **Rust CLI** - Parses commands and addresses a named logical lane
2. **Rust runtime host** - Owns all lanes and uses direct CDP, with no Node.js required

The selected runtime host starts automatically on the first command and persists between commands for fast subsequent operations. New per-session daemon creation is rejected. Existing legacy daemons remain reachable only for an explicit ownership handoff. To auto-shutdown the runtime host after a period of inactivity, set `AGENT_BROWSER_IDLE_TIMEOUT_MS` (value in milliseconds). When set, the host closes its browsers and exits after receiving no commands for the specified duration.

Persisted service browser-health reconciliation runs every 60000 ms while the daemon is alive. Set `AGENT_BROWSER_SERVICE_RECONCILE_INTERVAL_MS` to change the interval. Use `0` to disable the background loop. Due active service monitors are also enqueued every 60000 ms by default; set `AGENT_BROWSER_SERVICE_MONITOR_INTERVAL_MS=0` to disable monitor scheduling. Use `agent-browser service monitors run-due` for an immediate due-monitor pass without waiting for the next scheduler tick. Use `agent-browser service monitors pause <id>` and `agent-browser service monitors resume <id>` when a noisy monitor needs an explicit operator state change. Use `agent-browser service monitors triage <id>` to acknowledge the related monitor incident and clear reviewed failures together, or `agent-browser service monitors reset <id>` when only the failure count should be cleared while keeping retained evidence.

**Browser Engine:** Uses Stock Google Chrome or configured Chromium StealthCDP. The `--engine` flag selects between `chrome` and `lightpanda`. Supported browsers: Chromium/Chrome (via CDP) and Safari (via WebDriver for iOS).

## Platforms

| Platform    | Binary      |
| ----------- | ----------- |
| macOS ARM64 | Native Rust |
| macOS x64   | Native Rust |
| Linux ARM64 | Native Rust |
| Linux x64   | Native Rust |
| Windows x64 | Native Rust |

## Usage with AI Agents

### Just ask the agent

The simplest approach is to tell your agent to use it:

```
Use agent-browser to test the login flow. Run agent-browser --help to see available commands.
```

The `--help` output is comprehensive and most agents can figure it out from there.

### AI Coding Assistants (recommended)

Add the skill to your AI coding assistant for richer context:

```bash
npx skills add vercel-labs/agent-browser
```

This works with Claude Code, Codex, Cursor, Gemini CLI, GitHub Copilot, Goose, OpenCode, and Windsurf. The skill is fetched from the repository, so it stays up to date automatically. Do not copy `SKILL.md` from `node_modules` as it will become stale.

### Claude Code

Install as a Claude Code skill:

```bash
npx skills add vercel-labs/agent-browser
```

This adds the skill to `.claude/skills/agent-browser/SKILL.md` in your project. The skill teaches Claude Code the full agent-browser workflow, including the snapshot-ref interaction pattern, session management, and timeout handling.

### AGENTS.md / CLAUDE.md

For more consistent results, add to your project or global instructions file:

```markdown
## Browser Automation

Use `agent-browser` for web automation. Run `agent-browser --help` for all commands.

Core workflow:

1. `agent-browser open <url>` - Navigate to page
2. `agent-browser snapshot -i` - Get interactive elements with refs (@e1, @e2)
3. `agent-browser click @e1` / `fill @e2 "text"` - Interact using refs
4. Re-snapshot after page changes
```

## Integrations

### iOS Simulator

Control real Mobile Safari in the iOS Simulator for authentic mobile web testing. Requires macOS with Xcode.

**Setup:**

```bash
# Install Appium and XCUITest driver
npm install -g appium
appium driver install xcuitest
```

**Usage:**

```bash
# List available iOS simulators
agent-browser device list

# Launch Safari on a specific device
agent-browser -p ios --device "iPhone 16 Pro" open https://example.com

# Same commands as desktop
agent-browser -p ios snapshot -i
agent-browser -p ios tap @e1
agent-browser -p ios fill @e2 "text"
agent-browser -p ios screenshot mobile.png

# Mobile-specific commands
agent-browser -p ios swipe up
agent-browser -p ios swipe down 500

# Close session
agent-browser -p ios close
```

Or use environment variables:

```bash
export AGENT_BROWSER_PROVIDER=ios
export AGENT_BROWSER_IOS_DEVICE="iPhone 16 Pro"
agent-browser open https://example.com
```

| Variable                   | Description                                     |
| -------------------------- | ----------------------------------------------- |
| `AGENT_BROWSER_PROVIDER`   | Set to `ios` to enable iOS mode                 |
| `AGENT_BROWSER_IOS_DEVICE` | Device name (e.g., "iPhone 16 Pro", "iPad Pro") |
| `AGENT_BROWSER_IOS_UDID`   | Device UDID (alternative to device name)        |

**Supported devices:** All iOS Simulators available in Xcode (iPhones, iPads), plus real iOS devices.

**Note:** The iOS provider boots the simulator, starts Appium, and controls Safari. First launch takes ~30-60 seconds; subsequent commands are fast.

#### Real Device Support

Appium also supports real iOS devices connected via USB. This requires additional one-time setup:

**1. Get your device UDID:**

```bash
xcrun xctrace list devices
# or
system_profiler SPUSBDataType | grep -A 5 "iPhone\|iPad"
```

**2. Sign WebDriverAgent (one-time):**

```bash
# Open the WebDriverAgent Xcode project
cd ~/.appium/node_modules/appium-xcuitest-driver/node_modules/appium-webdriveragent
open WebDriverAgent.xcodeproj
```

In Xcode:

- Select the `WebDriverAgentRunner` target
- Go to Signing & Capabilities
- Select your Team (requires Apple Developer account, free tier works)
- Let Xcode manage signing automatically

**3. Use with agent-browser:**

```bash
# Connect device via USB, then:
agent-browser -p ios --device "<DEVICE_UDID>" open https://example.com

# Or use the device name if unique
agent-browser -p ios --device "John's iPhone" open https://example.com
```

**Real device notes:**

- First run installs WebDriverAgent to the device (may require Trust prompt)
- Device must be unlocked and connected via USB
- Slightly slower initial connection than simulator
- Tests against real Safari performance and behavior

### Browserless

[Browserless](https://browserless.io) provides cloud browser infrastructure with a Sessions API. Use it when running agent-browser in environments where a local browser isn't available.

To enable Browserless, use the `-p` flag:

```bash
export BROWSERLESS_API_KEY="your-api-token"
agent-browser -p browserless open https://example.com
```

Or use environment variables for CI/scripts:

```bash
export AGENT_BROWSER_PROVIDER=browserless
export BROWSERLESS_API_KEY="your-api-token"
agent-browser open https://example.com
```

Optional configuration via environment variables:

| Variable                   | Description                                      | Default                                 |
| -------------------------- | ------------------------------------------------ | --------------------------------------- |
| `BROWSERLESS_API_URL`      | Base API URL (for custom regions or self-hosted) | `https://production-sfo.browserless.io` |
| `BROWSERLESS_BROWSER_TYPE` | Type of browser to use (chromium or chrome)      | chromium                                |
| `BROWSERLESS_TTL`          | Session TTL in milliseconds                      | `300000`                                |
| `BROWSERLESS_STEALTH`      | Enable stealth mode (`true`/`false`)             | `true`                                  |

When enabled, agent-browser connects to a Browserless cloud session instead of launching a local browser. All commands work identically.

Get your API token from the [Browserless Dashboard](https://browserless.io).

### Browserbase

[Browserbase](https://browserbase.com) provides remote browser infrastructure to make deployment of agentic browsing agents easy. Use it when running the agent-browser CLI in an environment where a local browser isn't feasible.

To enable Browserbase, use the `-p` flag:

```bash
export BROWSERBASE_API_KEY="your-api-key"
agent-browser -p browserbase open https://example.com
```

Or use environment variables for CI/scripts:

```bash
export AGENT_BROWSER_PROVIDER=browserbase
export BROWSERBASE_API_KEY="your-api-key"
agent-browser open https://example.com
```

When enabled, agent-browser connects to a Browserbase session instead of launching a local browser. All commands work identically.

Get your API key from the [Browserbase Dashboard](https://browserbase.com/overview).

### Browser Use

[Browser Use](https://browser-use.com) provides cloud browser infrastructure for AI agents. Use it when running agent-browser in environments where a local browser isn't available (serverless, CI/CD, etc.).

To enable Browser Use, use the `-p` flag:

```bash
export BROWSER_USE_API_KEY="your-api-key"
agent-browser -p browseruse open https://example.com
```

Or use environment variables for CI/scripts:

```bash
export AGENT_BROWSER_PROVIDER=browseruse
export BROWSER_USE_API_KEY="your-api-key"
agent-browser open https://example.com
```

When enabled, agent-browser connects to a Browser Use cloud session instead of launching a local browser. All commands work identically.

Get your API key from the [Browser Use Cloud Dashboard](https://cloud.browser-use.com/settings?tab=api-keys). Free credits are available to get started, with pay-as-you-go pricing after.

### Kernel

[Kernel](https://www.kernel.sh) provides cloud browser infrastructure for AI agents with features like stealth mode and persistent profiles.

To enable Kernel, use the `-p` flag:

```bash
export KERNEL_API_KEY="your-api-key"
agent-browser -p kernel open https://example.com
```

Or use environment variables for CI/scripts:

```bash
export AGENT_BROWSER_PROVIDER=kernel
export KERNEL_API_KEY="your-api-key"
agent-browser open https://example.com
```

Optional configuration via environment variables:

| Variable                 | Description                                                                      | Default |
| ------------------------ | -------------------------------------------------------------------------------- | ------- |
| `KERNEL_HEADLESS`        | Run browser in headless mode (`true`/`false`)                                    | `false` |
| `KERNEL_STEALTH`         | Enable stealth mode to avoid bot detection (`true`/`false`)                      | `true`  |
| `KERNEL_TIMEOUT_SECONDS` | Session timeout in seconds                                                       | `300`   |
| `KERNEL_PROFILE_NAME`    | Browser profile name for persistent cookies/logins (created if it doesn't exist) | (none)  |

When enabled, agent-browser connects to a Kernel cloud session instead of launching a local browser. All commands work identically.

**Profile Persistence:** When `KERNEL_PROFILE_NAME` is set, the profile will be created if it doesn't already exist. Cookies, logins, and session data are automatically saved back to the profile when the browser session ends, making them available for future sessions.

Get your API key from the [Kernel Dashboard](https://dashboard.onkernel.com).

### AgentCore

[AWS Bedrock AgentCore](https://aws.amazon.com/bedrock/agentcore/) provides cloud browser sessions with SigV4 authentication.

To enable AgentCore, use the `-p` flag:

```bash
agent-browser -p agentcore open https://example.com
```

Or use environment variables for CI/scripts:

```bash
export AGENT_BROWSER_PROVIDER=agentcore
agent-browser open https://example.com
```

Credentials are automatically resolved from environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`) or the AWS CLI (`aws configure export-credentials`), which supports SSO, profiles, and IAM roles.

Optional configuration via environment variables:

| Variable                   | Description                                                          | Default          |
| -------------------------- | -------------------------------------------------------------------- | ---------------- |
| `AGENTCORE_REGION`         | AWS region for the AgentCore endpoint                                | `us-east-1`      |
| `AGENTCORE_BROWSER_ID`     | Browser identifier                                                   | `aws.browser.v1` |
| `AGENTCORE_PROFILE_ID`     | Browser profile for persistent state (cookies, localStorage)         | (none)           |
| `AGENTCORE_SESSION_TIMEOUT`| Session timeout in seconds                                           | `3600`           |
| `AWS_PROFILE`              | AWS CLI profile for credential resolution                            | `default`        |

**Browser profiles:** When `AGENTCORE_PROFILE_ID` is set, browser state (cookies, localStorage) is persisted across sessions automatically.

When enabled, agent-browser connects to an AgentCore cloud browser session instead of launching a local browser. All commands work identically.

Selected-workspace diagnostics and contextual chat use the explicitly selected owned tab. A missing target does not substitute another page in the same browser. Browser-wide activity remains scoped to its owner. Diagnostic copies and contextual chat exports omit URL userinfo, query strings and fragments; opaque URL payloads are omitted. Live URLs and explicit Copy URL remain unchanged. This does not remove arbitrary secrets from prose or path segments.

## Retained process identity diagnostics

Linux runtime services preserve PrivateTmp isolation when inspecting browsers
retained across runtime generations. If that namespace blocks executable
observation, a bounded read-only helper runs the same binary through the user
service manager and verifies the PID, boot and process start identity before
accepting the result. It does not change browser ownership or access grants.
If observation still fails, browser health retains
`processIdentityAssessmentReason` and `processObservationFailure`; access-plan
`decision.profileReuse.unavailableBrowsers` carries those reasons instead of
leaving an occupied profile explained only as no compatible browser. Inspect
that evidence before retrying. A helper timeout or unavailable user manager
leaves ownership unproven.

A capability binding from an older owner generation remains unproven for that
capability. A new shared-local client can still reuse an exactly matched current
browser when the current profile policy admits its stable subject. This does
not refresh the old capability binding or grant it lifecycle authority.
Restricted profiles, inconsistent profile identities and future-generation
bindings still fail admission; registered clients must use guarded rejoin.

Reattaching to the same verified browser preserves its original host, display
allocation, launch metadata and recorded profile path. A CDP attachment is a
connection to that browser, not a replacement launch. Preservation requires
matching current-boot process identity, endpoint and profile; a changed process
receives fresh metadata.

Reuse requests keep caller-supplied posture constraints without adding defaults
intended for a replacement launch. For older records whose CDP attachment erased
the headed host and display fields, an explicitly selected route can recover
those fields from one matching retained allocation after current owner, process,
endpoint and X11 window proof. Recovery compares state again before writing and
leaves permissions, readiness and display-isolation claims unchanged. A failure
names the predicate as `retained_launch_recovery_failed`.

Remote-headed Xvfb allocation checks both filesystem and Linux abstract X11
sockets. A live abstract socket reserves its display even when PrivateTmp hides
the pathname socket. An unreadable abstract-socket census remains unknown and
cannot authorize allocation or stale-lock cleanup.

If Xvfb exits or times out during startup, the error includes its first 4096
stderr bytes and a private log path under `~/.agent-browser/tmp/xvfb-launches`.
The X server writes directly to that private file, so retaining it across a
runtime restart does not depend on a logging pipe. Unavailable log capture is
reported with the startup failure and does not itself prevent launch.

A newly installed development lane with an optional, unconfigured presentation
provider records an empty route inventory so headless work can start. It does
not report presentation ready. Existing provider inventories and retained routes
are preserved; a missing inventory for a staged provider remains an error.

Lease rows with an exact terminal owner generation, satisfied cleanup evidence,
no browser projection and no active subordinate work remain visible as
`historical` with read actions only. They do not create current lease blockers.
Mismatched generations, pending transfers and current work remain blocking.

## License

Apache-2.0


Authenticated dashboard operator focus uses the account's current controller
lease and the profile's `view_open` permission. The viewport requests focus only
after explicit controller takeover succeeds. The broker binds that request to
the exact browser, session, profile, target, controller epoch and policy revision;
the daemon rechecks it while holding the route effect fence. Agent tab ownership
stays unchanged. Observer accounts cannot acquire controller authority. For
`operator_focus_*` failures, inspect the request's Service trace, current profile
policy and controller lease before requesting focus again.

Operator focus refuses an existing desktop interaction instead of cancelling it.
A refused authority check releases its temporary focus guards and preserves the
agent's tab ownership and interaction authority.

Operator-focus request provenance records the authenticated dashboard account as
`clientSubjectId` with `authenticated-ingress` assurance, while retaining the
caller-provided service, agent and task labels separately. The signed focus token
is not a provenance field.

The dashboard sends operator focus through its authenticated request path.
A current controller lease may have no expiry; it remains valid until release
or controller replacement. Each signed focus request still has its own short
expiry and must match the current controller epoch.

After a runtime-host restart, durable-handoff resolution prepares the exact
retained owner lane before using its saved HTTP port. A failed preparation
returns `durable_handoff_owner_prepare_failed` without sending the resolve
command to a stale listener.

A retained browser with a current Ready owner reconnects to the exact handoff
target after profile, process, endpoint and owner checks. This preserves the
existing ownership generation and does not create a replacement browser or tab.
An ownership refusal remains a failed resolution with its original cause and
inspection recourse; it must not be treated as an automatic convergence retry.

### Production presentation recovery inventory

Production recovery inventory uses `AGENT_BROWSER_PRODUCTION_PRESENTATION_INVENTORY_PATH`
(an absolute path) and schema `agent-browser.production-presentation-inventory.v1`.
The CLI dotenv loader applies this path and the presentation capacity settings
to direct and staged runtime-host launches from `~/.agent-browser/.env`.
Set `environment` to `production`, `bootEpoch` to the current boot identity, and
provide `routes` containing `routePoolEntryId`, `routeId`, `displayAllocationId`,
`displayName`, `routeUser`, and `connectionId`. Every entry must match existing
Service custody and current process/display ownership. This configures capacity
without rewriting route records or claiming operator visibility. Existing human
controllers and capacity reservations remain protected. Do not also configure
`AGENT_BROWSER_PRESENTATION_PROVIDER_INVENTORY_PATH`, which remains development-only.
Set the existing `AGENT_BROWSER_PRESENTATION_WARM_MINIMUM`,
`AGENT_BROWSER_PRESENTATION_HARD_MAXIMUM`, `AGENT_BROWSER_PRESENTATION_HUMAN_RESERVE`,
`AGENT_BROWSER_PRESENTATION_RECOVERY_RESERVE`, and
`AGENT_BROWSER_PRESENTATION_MAX_QUEUE_DEPTH` for the admitted provider inventory.
A changed boot or binding requires requalification; never relabel a development
inventory as production.
If production inventory validation fails, Service State remains readable and
retains existing custody. `presentationCapacity.admissionError` and the capacity
projection’s `bindingWarnings` report the cause; admitted capacity becomes zero
and new presentation effects are refused with `inventory_admission`. Restore
the configured inventory and its ownership evidence to requalify capacity.
Ordinary browser diagnostics remain available during the outage.


## Remote View application runtime

Native cold launches require an absolute profile directory. Invalid relative catalog paths return `browser_session_profile_path_not_absolute`; select an existing managed profile or register the intended absolute directory instead of guessing a replacement. Local capacity failures return `browser_launch_resource_pressure:<reason>`. These preflight failures occur before durable launch custody and may be retried after correcting the cause. Failures after custody admission still require readback; an empty recorded PID does not prove process absence.

A retained view request is replayed with its original key after an interrupted
reply. When the provider proves that grant terminal, the client records that
outcome and renews the view once under the same durable handoff. Ambiguous
responses preserve the pending request and do not select a replacement key.
For an expired published grant, the session manager validates the retained
issuance against the current assignment and renews once under the same handoff.
A completed issuance whose reply was not published is read from its original
durable mutation record. Its validated expiry permits one renewal after a
desktop-generation change without rewriting that prior intent. Pending,
unexpired, malformed or differently bound records still fail closed. Prior
issuance history remains intact; dashboard presentation reads do not issue grants.
Grant issuance alone does not establish operator-visible readiness.

Use `agent-browser remote-view resolve <handoff-id>` to check an existing handoff
without opening another browser or replacing its URL. It refuses closed sessions.
A converging response is pending readiness; attach only after status is opened
and operatorVisible.state is ready. The session manager may renew an expired
grant while retaining the handoff identity.

A valid retained operator handoff keeps its exact logical session and tab
through browser idle closure and client reconnect. It does not disable the
browser's five-minute idle reaper. After service restart, the reaper loads
retained ownership without waiting for a client request. When every peer is idle and no active operation
holds custody, the process closes once; reconnect through the same handoff
recovers the retained identities after positive process and profile absence. A reused PID is allowed only when current process identity proves it unrelated and a fresh census proves the retained profile absent. Unknown identity or profile occupancy blocks recovery; unrelated processes are preserved.
Explicitly closing the tab or session ends that logical target. A handoff grants
no additional access. Requester-selected retention and browser TTL extensions
remain a separate delivery gate.



With origin and pool configured, `remote-view open` uses the managed browser
session owner instead of requiring a historical presentation route first. An
explicit runtime profile and absolute existing profile directory register one
persistent profile binding; conflicting IDs or paths are rejected. Opening
returns `converging` with pending operator visibility until the presentation
join is proved. This does not establish a ready viewer or matched browser-build
proof for clients that require them.


Managed Remote View focus first selects the addressed CDP target, then reads
current provider windows against the retained launch assignment. It requires
exactly one active window with positive dimensions for the owned browser PID.
Missing, inactive, ambiguous or stale window evidence prevents focus qualification;
`remote_view_focus_window_readback_required` identifies unavailable readback and
`remote_view_focus_owned_window_unproven` identifies missing owned foreground proof.
This window check does not establish viewer connectivity or operator readiness.

For a token-protected control service, set `AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE`
to its absolute private token file. The file must be regular, owned by the service
user, have no group or other permissions, and contain 16 to 256 visible ASCII
characters with at most one trailing newline. Symlinks are rejected. This bearer
authenticates control requests; native viewer authentication and the dedicated
handoff callback use separate credentials. Development publication retains both
control and callback token file paths without copying their contents.

Dashboard selection and Share run in order on each native desktop. A selection
on a different desktop does not delay sharing.

For ordinary managed browser sessions, configure `AGENT_BROWSER_REMOTE_VIEW_ORIGIN`
with the Remote View HTTP origin on a literal loopback address, such as
`http://127.0.0.1:9000`, and `AGENT_BROWSER_REMOTE_VIEW_POOL` with its configured
pool name. Set `AGENT_BROWSER_REMOTE_VIEW_APPLICATION` when the application
selector differs from the default `agent-browser`. Set origin and pool together.
Set `AGENT_BROWSER_REMOTE_VIEW_DESKTOP_COUNT` to the warm desktop minimum
(default: `1`), within the application's Remote View pool policy. A new browser
request prefers a ready window-free desktop, with background replenishment of one
ready spare when capacity permits. At the provider limit, independent profiles
wrap around eligible healthy desktops; existing browsers stay in place. Unknown
or unsafe destinations remain excluded. Sessions sharing one profile continue to
share one browser and use separate task tabs. Status,
healthy session reuse and runtime construction do not allocate desktops.
An interrupted acquisition retains its original request across restart. The next
placement request reconciles that same provider idempotency key and requires the
assignment in current inventory before launch. Failed reconciliation returns
`remote_view_pool_acquisition_readback_required`; it does not allocate using a new key.
For Native target or focus failures, check `failure.providerCause`. `viewer_mapping_pending` means Remote View has not confirmed the desktop connection. `verification_overdue` means its readiness proof expired. Check the original desktop before retrying. Focus may already have changed.

A terminal `remote_view_pool_provisioning_failed` means provisioning failed and no replacement succeeded. After Remote View provisioning is available, submit a fresh browser open for the same task. If supplying a request ID, use a new one. A new open may acquire a fresh desktop while background maintenance preserves the failed request.

If the open fails before creating a task, call `browser_command` with action `failure_log` and the returned `failure.occurrenceId` in `params.occurrenceId`. The matching record contains `details.providerCause` and `details.executableNextAction`.
If the same-key replay returns a released assignment, reconciliation records that
exact terminal outcome only when current inventory contains the identical record.
It never makes released capacity active. The next demand can then use a fresh
acquisition key without rewriting history. Assignment, registration, pool,
desktop and generation must match; inventory absence alone is insufficient.

Browser placement reads current public inventory and windows, then refreshes
exact desktop identity before launch. Occupied healthy desktops retain their
assignments and become eligible for wrap-around only at the growth limit. Unknown
window observations cannot qualify a desktop as free or eligible for wrap-around.
When existing assignments have no observable viewing target, a fresh browser open requests another desktop until it finds a usable one or reaches the pool limit, provided the previous acquisition is confirmed. A confirmed replacement remains eligible if another desktop leaves the pool. Before reporting that no target is usable, a fresh open rechecks transient observation failures once. At the limit, restore a viewing target or make capacity available before opening again.
Replacement browsers follow the same vacancy preference and persisted wrap-around
order after the original process is proven absent. Live profile reuse stays on
its existing desktop, and explicit desktop placement remains binding.
An unrelated unavailable destination does not veto a separately proven usable
one. If no eligible destination is proven, placement returns an actionable error. Managed commands address the session's current
tab through its managed owner, without a second legacy tab-catalog lookup.
Conflicting explicit target selectors are rejected. Agent Browser launches its own browser with fresh private environment inputs
from Remote View. Local sessions use their existing runtime when these settings
are absent. When two or more assignments are positively unused, background
maintenance returns excess assignments while retaining one ready spare. Native
Remote View owns physical retirement under its configured continuous idle
cooldown. Configure `idle_retention_seconds = 900` for the initial 15-minute
cooldown and `minimum_reserved = 1`; resumed use resets eligibility.

With Remote View configured, an ordinary `open` request admits a managed session
automatically. Socket and queued ordinary browser commands use the same managed
session owner. Queued commands preserve explicit profile selectors and apply
command policy and confirmation before dispatch. Use `--runtime-profile` for an exact catalog profile; `--profile`
may name a catalog profile or its recorded directory. Conflicting selectors fail
before allocation. Without an explicit profile selector, both `remote-view open`
and ordinary commands use a disposable profile; implicit CLI startup defaults
do not select a catalog profile. Later requests reuse its browser and current tab. JSON responses include
`browserSession` with the session, profile, browser, tab and target identities.
Configured Remote View responses also retain a stable `browserSession.handoffId`
for that logical tab before responding. It survives restart and is reused on
subsequent commands. `browserSession.handoffUrl` is its durable
`/remote-view/<handoff-id>` path on the authenticated Agent Browser dashboard.
Resolve relative paths against that dashboard's HTTPS origin.
Closed or expired handoff links return HTTP 410 with an actionable explanation.
A closed task requires a new task and handoff; reconnecting its old link cannot
select a replacement browser. Ordinary browser commands after `close` can start
a fresh disposable browser, so issue another `close` when that new work ends.
For this identity, `service_remote_view_handoff_resolve` retains a view request
before provider issuance and reuses a qualified grant after restart. It reports
`status=converging` and `operatorVisible.state=pending` until tab-specific
presentation is proved. Grant issuance alone does not mean the tab is visible.

On Linux, opening an explicit profile first reconciles its current browser from physical profile, process and CDP evidence. Missing or stale inventory is repaired during acquisition. Each task gets its own tab, and closing a task preserves peer tabs and browsers whose lifecycle it does not own. Retained local-browser sessions with a free profile can resume on a native Remote View desktop while keeping their logical session identity. Desktop identity comes from current native window evidence.

`service browsers` includes existing Browser Session Manager records using their
exact browser ID, PID, active session IDs and canonical `cdpEndpoint`. This
read-only projection creates no runtime state and does not establish fresh CDP
health or operator visibility. Clients verify connection after resolving the
endpoint; inventory IDs never grant lifecycle authority.

Managed open and handoff resolution report `operatorVisible.state=ready` only
when the exact tab has owned foreground-window proof and Remote View reports
current installed desktop and Guacamole transport readiness for the retained
grant. The configured HTTPS public origin must match the provider observation.
Missing or stale proof keeps open pending with an actionable reason. This route
qualification does not prove connected viewer pixels or input; those require
live acceptance after opening the authenticated handoff.

Configure the runtime host and dashboard processes with the same reviewed
`AGENT_BROWSER_REMOTE_VIEW_ORIGIN`, `AGENT_BROWSER_REMOTE_VIEW_POOL`, and
`AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN`. The public origin must be Remote View's
external HTTPS origin. Opening the durable handoff authenticates the operator,
checks the desktop's current Agent Browser assignment and lifecycle generation,
and navigates directly to Remote View's native desktop route in the same tab.
It does not activate the original browser tab, issue or renew an Agent Browser
viewer grant, select a dashboard workspace, or require another Open desktop click.

In the default browser workspace, a selected tab missing from current inventory
removes its stale viewer and offers Refresh browsers. The pending refresh is
shown explicitly. The requested selection and peer tabs remain unchanged;
refresh does not automatically choose another tab.
Dashboard/profile permission rejections offer access-check guidance before retrying.

After a service restart, selecting an existing live task reconnects its recorded browser without changing its process, tab, profile or document. A browser that cannot be verified remains unavailable; selection does not launch a replacement.

Native workspace embedding requires the dashboard and Remote View to share a
public origin. When an iframe opens the durable link, its read-only redirect
selects Remote View's existing workspace mode; native authentication and its
same-origin framing policy still apply. Ordinary top-level links keep the
standalone viewer. Preparing a handoff for an exact existing managed target
without a URL preserves its live document instead of navigating or relaunching.

When a still-valid link has lost its retained target, the read-only public locator
redirects to Remote View's native authenticated recovery continuation. The native
gateway rejects prefetch and non-document requests, authenticates the operator,
and requests recovery from the browser owner before redirecting to the current
native viewer. Keep the same opaque link. Recovery restores the retained task URL;
it does not restore lost in-memory page state or record successful human use.

For this optional private integration, configure
`AGENT_BROWSER_NATIVE_HANDOFF_TOKEN_FILE` on the Agent Browser dashboard process
and `REMOTE_VIEW_AGENT_BROWSER_HANDOFF_TOKEN_FILE` on the Remote View gateway to
reference the same dedicated private bearer file. Use an absolute regular file
owned by the service user with no group or other permissions. Configure
`REMOTE_VIEW_AGENT_BROWSER_HANDOFF_ENDPOINT` with the dashboard's explicit numeric
loopback HTTP origin and port. Never expose the capability or callback as an
operator link. The callback accepts only the fixed native-resume request from the
authenticated gateway; browser cookies do not authenticate it. Missing or invalid
configuration fails closed. Source qualification does not activate installed
configuration or ingress.

Remote View owns viewer authentication, input and viewer lifetime. Existing
consumer-grant records are not access requirements for this desktop link.
Keep the durable Agent Browser handoff as the bookmark so current placement
is resolved each time it opens. Missing or unowned desktops fail the ownership
join; the link never substitutes a peer desktop. The native desktop chooser uses
Remote View's existing operator visibility rules.

With Remote View configured, `tab_new` uses the managed owner. Its first request
uses the new session's initial tab; later requests create a distinct tab and
handoff. Service callers can supply `params.tabRequestId` as a stable retry key.
An exact completed retry returns the retained result with the current transport
request ID, without another tab or navigation. Changed input conflicts with the
retained key. An unknown result returns
`browser_session_tab_creation_readback_required`; it remains pending across
restart and blocks another creation for the same named session. A distinct
named session on the same profile can proceed under its own normal ownership
checks. Automatic reconciliation of pending requests remains unfinished. Legacy service tab handles still
require their explicit managed join; this path does not fabricate one.

Successful navigations retain their URL in durable session history.

On Linux, managed Remote View open honors explicit `stock_chrome` and
`chromiumQ` selections. Chromium Stealth requires a ready configured
build manifest. An incompatible executable already using the selected profile
returns `browser_build_reuse_conflict` before navigation. Successful selection
returns `browserBuildProof` from the actual process executable. This proof does
not establish operator viewing readiness.

Opening a durable handoff restores an idle-cleaned retained browser before redirecting to its current Remote View desktop. Ordinary automation commands also recover the same retained browser after idle cleanup, so continuation does not require opening the handoff link first. Explicitly closed sessions stay closed. The existing profile and handoff identity are preserved; no temporary viewer grant is required.

A valid handoff remains usable after its task is closed. Open the same link and
select **Reopen task**. Reading the page does not recreate the task. If its saved
profile is unavailable, the page explains that previous sign-ins and unsaved work
will not be restored and offers a separate **Reopen with a new profile** choice
for disposable tasks. Named profiles are never silently replaced. Expired and
deleted links remain terminal. Software callers use
`service_remote_view_handoff_resolve` with `handoffOperation="reopen"`, or
`handoffOperation="reopen_with_new_profile"` after accepting the disclosed loss.
Retries rejoin the retained request; explicit reopening prepares interactive
assistance on the resulting exact target.

A still-valid handoff for an automatically expired task recreates its addressed tab from retained task intent. It reuses an eligible recorded profile and browser, or wakes a browser through the existing owner. A cleaned disposable allocation can be recreated through its recorded policy. The original handoff URL and link expiry remain unchanged; the resolver does not select an unrelated current tab. Page memory is not restored. If a tab-creation outcome is unknown, obtain readback instead of blindly retrying. This automatic path leaves explicitly closed tasks awaiting an operator choice; expired links remain terminal.

Software callers configure an addressed tab through `service_remote_view_handoff_resolve` with `params.handoffOperation="set_tab_lifetime"` and `params.tabInactivityMs`. A positive value expires the tab after that many milliseconds without tab activity; 0 makes its retention perpetual. The policy is persisted separately from link lifetime. `inspect` reports `tabLifetime` alongside link expiry. Configuration does not navigate, open a viewer or renew link validity. Reaping an expired tab preserves its peer tabs and link; active claims on that tab still apply. A person's input through an interactive handoff renews the window of the exact tab they work in. A connected viewer alone is not tab activity and does not renew this window, but it still prevents automatic closure of the browser.

Handoff properties: `inspect` on `service_remote_view_handoff_resolve` reports `taskMetadata` captured once on the actual tab. Managed commands can supply `serviceName`, `agentName`, `humanName`, `originKind`, `taskName`, `purpose`, `requestId` and `jobId` (or broker `serviceJobId`). These are descriptive fields marked `attribution="supplied"`, not authenticated identity. Missing attribution is `unknown`; absent fields remain null. `createdAtMs` identifies original tab creation. Later inspection does not replace original context. Context persists separately from link lifetime and accompanies automatic target recreation.

`taskMetadata.firstHumanUseAtMs` records the first exact-target human-use acknowledgement after qualified native focus. It is absent before use and does not infer an originating person or authenticated creation identity. Agent readiness, rejected acknowledgements and duplicate use do not set or advance it. Public HTTP and MCP service requests reject caller-supplied human-use evidence and the internal acknowledgement operation; authenticated presentation navigation registers exact continuation context. Use is recorded only after the native provider qualifies an authenticated connection, a delivered display frame and its matching acknowledgement, and the browser owner rejoins the current target. The value persists through restart and automatic target expiry.

Pressure retirement accepts `params.pressureInactivityMs` with `set_tab_lifetime`. A positive value opts the tab into retirement after that much inactivity when its disposable-profile count or byte quota requires space; 0 disables it, and omission preserves its setting. It is independent from ordinary tab inactivity and link expiry. Pending-human holds, ineligible peer work and active native viewers protect the target. Automatic retirement rechecks current Service State activity under a guard held through tab and browser close effects; newly admitted controller or operation activity defers close. Explicit close follows its separate user intent. Scheduled cleanup uses a separate profile-allocation guard and defers protected allocations. Quota cleanup qualifies every selected profile and browser together before any close or deletion, including profiles whose browsers already ended. Quota admission includes verified child processes of the selected browser; unrelated or unverified processes using the profile still defer retirement. The native candidate checks profile claims, profile operations, associated browser activity and process observations while retaining Service State exclusion through deletion. Controlled lifecycle and native activity checks qualify these protections. Workstation-wide pressure stress and the broader resource-history program remain separate.


Closing the last live tab in an Agent Browser-owned browser also ends its empty sessions and closes that browser. Its handoff records retain their separate link lifetime. Closing one tab preserves other live tabs; borrowed browsers remain under their external owner.

Automatic expiry of the last live tab also retires unprotected empty peer sessions in its owned browser, without creating replacement tabs. Active native viewers defer retirement, and shared browsers remain outside process custody.

Software callers change an existing valid link through `service_remote_view_handoff_resolve` with `params.handoffOperation="set_link_lifetime"` and `params.ttlMs`. A positive duration replaces its expiry with the edit time plus that duration; 0 selects perpetual validity. This can shorten a finite link or make a perpetual link finite. It persists across restart and works after automatic target expiry without recreating the target, preparing presentation or changing tab retention. Invalid or overflowing durations leave the link unchanged. `extend` retains its existing behavior of preserving a longer expiry. An already-expired link remains rejected for lifetime edits; explicit deletion remains available.

Software callers delete a link through `service_remote_view_handoff_resolve` with `params.handoffOperation="delete"`. The owner removes only that durable link record and returns `status="deleted"`. The URL becomes unusable across restart; the target tab, browser, session, tab lifetime and pending-human hold are preserved. Deletion also accepts an expired link and does not recreate a missing target or prepare presentation.

The owner operation `service_remote_view_handoff_resolve` with `params.handoffOperation="prepare_human"` and `params.pendingHumanRetentionMs` records a pending-human hold on the addressed tab. A positive value sets a maximum duration; 0 holds without an automatic deadline. `inspect` reports `pendingHuman` separately from link expiry and tab inactivity. The hold survives restart and does not navigate or open a viewer. The browser owner reads successful-use evidence through the private native provider transport, joined to the retained handoff, exact tab/target and current lifecycle/viewing generations. Caller-supplied `humanUseEvidence` is rejected. Pending, expired or failed native viewing preserves the hold. Qualified use and exact native focus release the hold and resume tab inactivity. Ordinary agent readiness resolution leaves the hold intact. Native `remote_view_open` automatically prepares this hold after successful browser work. Software managed commands can request it with `humanHandoff=true`. `pendingHumanRetentionMs` overrides `AGENT_BROWSER_PENDING_HUMAN_RETENTION_MS`; the default 0 holds until use with no automatic deadline. Ordinary agent work does not prepare a human hold. Invalid configuration and overflowing pending deadlines are rejected before browser effects. Authenticated document navigation registers a continuation and redirects to the existing native viewer, including dashboard redirects that lose transient user activation. Registration does not require a fresh click on the API URL. The redirect and readiness do not acknowledge use; private owner polling consumes only provider-qualified use. Registration survives owner restart; replay preserves the first-use timestamp. Prefetches, background requests and missing navigation context retain the hold. This uses existing authentication and adds no operator confirmation step.

Handoff cards lead with the recorded task or purpose, then profile/session context when the task label is absent. Empty service, agent and human fields are omitted; missing creator context is shown once as Creator not recorded. Default tab retention and retained task records are labeled separately from live availability. Supply service, agent and task labels when creating a browser task; a job ID alone does not identify its creator. Later inspection or sharing does not rewrite original creation provenance.

Agent task creation requires nonblank `serviceName`, `agentName` and `taskName`. MCP `browser_open` records its known `agent` origin and rejects omissions before profile creation or transport startup. CLI `remote-view open` creation also requires `--origin-kind` alongside `--service-name`, `--agent-name` and `--task-name`; queued `remote_view_open` requests supply `originKind` in `params`. A local or authenticated request principal does not replace these descriptive labels. Dry-run planning and sharing an existing browser/target are exempt because they do not create a task. Reopening a retained handoff preserves its original context.

Native human handoff production prepares private observation context alongside the pending-human hold. A top-level opaque link validates retained intent and enters the existing native Remote View authenticated continuation without a Dashboard login. The public GET remains read-only; after native authentication, the browser owner prepares and selects the addressed tab before the native viewer opens. This also handles a live browser showing another tab, an exited process, or a changed physical observation through the same link. Prepared dashboard iframes retain the existing same-origin native workspace path. The private continuation uses the existing bounded native-handoff response budget at stable ingress; a delivered POST is not replayed to a fallback backend. The owner reaper refreshes short-lived observations while human use is pending; it does not extend the link or hold deadline. Current handoff presentation ignores released desktop-assignment history. It still requires one active assignment for the exact desktop generation and an exact match to published browser custody; multiple active assignments or a mismatch remain unavailable. An exact private producer `native_use_missing` response refreshes only the short native observation after current assignment readback. It preserves the durable link, addressed tab, first-use history and pending-human hold; timeouts, other errors and changed generations remain failures. A failed native handoff observation does not acknowledge human use or renew retention. Eligible TTL cleanup still runs under its existing activity and publication checks before the owner reports the observation error. A failed reaper response can therefore follow committed cleanup; read current owner state before deciding what remains. Automatic tab expiry in a shared browser without an Agent Browser Native desktop uses the existing service activity guards and closes only the task-owned target; it does not claim or close the borrowed browser. An unavailable ownership observation defers that browser while independent eligible tabs continue. A stale or expired observation is not successful use. Only provider-qualified native display confirmation and the exact browser-owner join record first use and release retention.





Normal client `remote-view open` and `remote-view resolve` use the native Remote View desktop readiness path when the Remote View application provider is configured. They preserve the logical handoff and profile without issuing an extra Agent Browser viewer grant. Remote View retains its existing operator authentication. During a runtime-host restart, client commands briefly wait for the existing endpoint to finish publishing before reporting it unavailable.

With the Remote View application provider, named-session batches keep their selected runtime profile and browser build. The shared browser owner launches or restores the browser when the navigation command runs.

New disposable-profile handoffs expire seven days after creation by default.
Durable-profile handoffs default to perpetual validity. Existing links keep
the lifetime minted for them. Link lifetime is independent of browser idle cleanup and
Remote View authentication or viewer lifetime. `remote-view open --handoff-ttl-ms
<milliseconds>` selects a positive lifetime for a newly issued link. JSON exposes
`handoffCreatedAtMs` and `handoffExpiresAtMs`. `remote-view inspect <handoff-id>`
shows expiry even after the link expires. `remote-view extend <handoff-id> --ttl-ms
<milliseconds>` ensures at least that much remaining time without shortening a
longer expiry. A still-valid link can be extended after its target tab expires.
Extension does not recreate a tab, restore a browser or issue a viewer grant.
Expired links return `remote_view_handoff_expired` (HTTP 410 on the deep-link
endpoint); opening or extending them cannot revive them. A subsequent normal
open can issue a new opaque link to the same retained tab. An already-connected
native viewer remains connected. Legacy links keep their recorded expiry, including no expiry, when the
shared owner loads the upgraded state; restarts do not renew them.
The dashboard Share dialog displays the lifetime returned with the link. Software
that needs the same display can pass `includeExpiry: true` to
`requestServiceRemoteViewHandoff()` to receive `handoffExpiresAtMs`. Null means
perpetual. An omitted field means the owner did not report the lifetime.
Service callers use `service_remote_view_handoff_resolve` with
`params.handoffOperation` set to `inspect` or `extend`; extension also supplies
positive `params.ttlMs`. New handoff requests can set `params.handoffTtlMs`.

Retention defaults are persisted in Browser Runtime SQLite. Explicit startup
settings update that policy; omitted settings preserve it across restart.
`AGENT_BROWSER_DURABLE_HANDOFF_TTL_MS` selects durable link retention (0 means
no time expiry); `AGENT_BROWSER_DISPOSABLE_HANDOFF_TTL_MS` selects disposable
link retention (0 means no time expiry). The durable default is 0 and the disposable
default is 604800000 ms. An explicit zero overrides the disposable default across restarts.
`AGENT_BROWSER_DISPOSABLE_INACTIVITY_MS` selects a positive disposable
inactivity lifetime, defaulting to 86400000 ms. Existing persisted finite policy
values remain configured until explicitly changed; set the matching link setting
to 0 to make newly issued links perpetual.
Policy changes apply to newly issued links. Existing finite links keep their
expiry, including already-expired links. Legacy links with no creation marker
receive creation metadata once without adding or changing their expiry. Extending an unlimited
link preserves its unlimited lifetime. Explicitly closed tasks await an explicit same-link reopen choice.


Explicit native Remote View build selections are retained per runtime profile.
Later launches and retained-browser recovery restore that profile's executable,
even after another client selects a different build or the shared owner restarts.
An incompatible executable already using the profile remains a build conflict.
Legacy records acquire their choice on the next explicit build request; the
upgrade does not guess a missing historical choice from profile contents.

Retained browser recovery reconciles an unobserved launch claim after proving the exact profile has no live process. The original claim remains in history. Provider environment checks run before process admission, so unavailable desktops do not create new launch claims.

Configure the native Remote View origin, pool, application and public origin in `~/.agent-browser/.env` or the process environment. When native Remote View settings are present, workstation installation and reconciliation verify the native application inventory, admitted pool, and existing protected lease authority. They do not provision RDP users, the RDP privileged helper, XRDP, Docker, or Guacamole. Partial native settings fail validation. Missing authority readiness requires a separate authority repair; a native upgrade does not install or replace that service. Live-browser upgrades prepare retained source owners before verifying that source writers are quiet. Candidate startup remains blocked until that stability check passes.


Native task observation and input use the existing Remote View owner. MCP
The opt-in `native_capture` parameter `loginControls: {profile: "english-chrome-v1", expectedAccount: "configured@example.invalid"}` enumerates supported login fields and saved-account entry candidates from current Native pixels and pinned English Tesseract evidence. It returns opaque frame-bound references and safe labels, with no raw OCR, image, password or field values. `native_input` parameter `loginTarget: {observationRequestId, targetRef, episodeId}` derives one OS click from the owner-retained observation. An immutable per-task episode permits username focus, the matching saved entry and independently observed filled-form submission, with at most three ordered inputs; unknown input never permits replay. Native window, generation, controller and visual fences remain required. Pixel candidates alone do not prove browser-native origin or authenticated access. Compact Chrome saved entries also require an aligned popup, an exact account row and same-frame mask dots. The popup may list several accounts; only the row for the expected account is offered. Several rows for that account are copies of one login, so the topmost is used. One bounded 2x OCR pass may refine that popup with the pinned local English engine; confidence, ambiguity and episode limits stay unchanged. A uniquely bounded dark submit button may use the same refinement only after an exact configured username and pixel-masked password are observed. Its caption must still match an allowed sign-in label at confidence 80 or higher; distinct buttons and conflicting account evidence remain refused.

Native `native_capture` and `native_input` accept optional `ownerTimeoutMs` (100 through 300000; omitted keeps the existing 10000 ms owner RPC default). An explicit allowance is one shared deadline from original command admission, including queue time and all owner subrequests. Optional `ownerDeadlineAtMs` requires `ownerTimeoutMs` and caps that allowance at the caller’s wall-clock deadline. Pass the remaining invocation allowance and deadline; expiry refuses a new owner request. These options never extend frame freshness, renew an episode, or permit replay after uncertain input.

Nested field outlines normalize only with bounded edge drift and either uninterrupted shared boundary ink or a compact connected flat interior corroborated by shared fill bands. Disconnected or distinct overlapping controls and conflicting kinds/accounts retain ambiguity. The detector retains an existing opaque target; conflicting value or mask evidence becomes unverified, never a masked-password assertion.

`@agent-browser/client/native-saved-login` exports `createNativeSavedLoginClient({callTool, store, verifyAccess, expectedAccount})`. The host supplies a cross-process serialized durable episode store and independent intended-account access verification. Call `resolve({taskId, episodeId})` with the original IDs across interruptions. Unsupported geometry, stale evidence, missing credentials or challenges return a typed human/uncertain outcome. Source fixtures do not qualify installed real saved-login acceptance; this routine never invokes a semantic worker. The SDK covers oversized windows with overlapping captures of at most one million pixels, deduplicates physical targets, and recaptures the selected tile before input. Coordinates remain absolute desktop pixels. Submit still requires the intended username and masked password in the same fresh frame; unsupported surfaces require assistance. The SDK timeoutMs option bounds each invocation and defaults to 300000 ms. Normal resolve preserves the recorded episode deadline. A qualified host may explicitly call `resolve({taskId, episodeId, allowAcknowledgedResume:true})` for one or two already acknowledged inputs. Public original acknowledgements, current ownership and positive next-input absence are checked before fresh capture and input. This mode preserves the original createdAtMs/deadlineAtMs and skips the verified prefix; pending or unknown input cannot be resumed this way. Native still admits at most three ordered inputs with fresh owner/frame/context proof and rejects clock rollback.

`browser_command` supports `native_capture` and `native_input`; discover their
arguments with `browser_discover`. CLI equivalent:
`agent-browser --json mcp browser-native TASK native_input '{"actions":[{"kind":"key","chord":"Tab"}]}'`.
HTTP clients send the same action, exact `sessionId` and `sessionName` to
`POST /api/command`. Capture returns a fresh, process-fenced window region;
input reports delivery separately from completed page effects. Observe after
an uncertain reply before deciding another input is appropriate. These actions
never attach CDP, acquire another task, or return explicit human takeover.
An unavailable Native owner or changed process/window returns remediation.
`native_ready` includes `inputReadiness` separately from its exact-window check.
It requires owner control authentication and inspects the exact lifecycle desktop's
consumer input policy; viewer delivery and control ownership remain separate.
Schema-1 public `ready` and legacy `local_ready` lifecycle states are accepted
only for the matching desktop generation with enabled input policy. Unknown or
non-ready states remain unverified; this does not grant Native control.
Before guarded input, the owner policy is rechecked without creating another task.
Configure the private `AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE` and use the
Remote View owner's supported consumer-scoped `selective_input = true` setup for
current and future owned allocations. Never borrow a different desktop or repair
hardcoded slots. Missing authentication and disabled input have distinct recourse.
Observation failures report no input dispatched; uncertain input retains its
original request and must not be replayed. Recovery diagnostics retain only safe
owner status/cause and do not establish that profile recovery succeeded.

Retained browser recovery can select a fresh Native assignment after proven
profile-process absence and an exact owner `released` record. It preserves the
original launch history and retains owner terminal evidence separately from local
cleanup completion. Missing inventory, a denial alone, mismatched identity or an
explicit fixed recovery target does not authorize relocation.

For an existing scoped `browser_policy` override, send `policyOverrideId` and
`requestId` at the top level of `browser_command` for either Native action.
The grant must match the exact task, action, request and current policy; a
mismatch remains denied. Preserving request identity never authorizes replay of
uncertain input. CLI `mcp browser-native` JSON uses the same `policyOverrideId`
and `requestId`. Raw HTTP `POST /api/command` sends `policyOverrideId` and
the matching request identity as `id`, together with exact `sessionId` and
`sessionName`; it does not use a `requestId` alias.
Mode conversion remains a separate explicit owner operation.


The rail's browser-mode menu offers **Duplicate profile**. Enter a copy name,
review affected tasks, and select the returned action. A running source closes
only after the selected confirmation. A source without qualified clean-close
history offers **Open source for review**. The copy has a new identity and
writable directory; source and copy evolve independently. Copy success does
not prove that stored authentication works in the copy.

Owned manual browsers close normally for copying even when desktop agent input
is disabled. If the close result is uncertain, inspect and cancel the original
operation before reviewing another attempt. A reboot does not substitute for
a clean source close.
Window readiness does not grant desktop input control.

After verifying a copy, close its task normally. Use `profile_duplicate` choice
`dispose_copy` with the original completed `operationId` and
`ownerConfirmed: true`, omitting `taskId`. The owner derives the exact copy
destination, refuses live or uncertain custody, and retains a durable disposal
receipt. Inspect an interrupted disposal and continue its original operation;
reusing its ID cannot create another copy. This choice preserves the source and
other profiles. Cancellation does not remove a completed copy.

A build inspection checks a file on disk. Duplication also verifies the running
source image on Linux. If `profile_duplicate_build_unavailable` appears, check
the image, step and OS reason in the CLI error or MCP `failure.buildCheck`.
Use `choice: "inspect"` with the original `operationId` and `sourceProfileId`
before trying another action. The source may already have opened.

Build inspection lists retained task records. Their tab counts do not prove
live activity. On Linux the supervised owner checks for prior-boot losses at
startup. It preserves uncertain ownership, shared work and human handoffs.
A same-boot restart alone never proves a browser has exited.

MCP: discover `profile_duplicate`, then use `browser_command` with
`action: "profile_duplicate"` and `params` containing `operationId`,
`sourceProfileId`, `destinationName`, `choice` and `launch`. An optional `taskId`
binds the source profile to that task. CLI:
`agent-browser --json mcp profile-duplicate '{"operationId":"copy-one","sourceProfileId":"PROFILE","destinationName":"Independent copy","choice":"prepare","launch":true}'`.
HTTP: send these fields and `action: "browser_session_profile_duplicate"` to
`POST /api/command`. Follow the returned actions using the same `operationId`;
set `ownerConfirmed: true` only for the explicitly selected consequential
choice. After a lost reply, reconcile that operation before attempting another
effect. Cancelling a request does not reopen a source already stopped.

### Profile Lab independent copies

Open **Profile Lab** from **Profiles and SiteGuides**. Select a source profile,
review its configured browser/version, mode and current work, then choose an
available target build and CDP-free or automation-connected mode. Give the copy
its own name in **Review independent copy**. The existing duplication owner
reviews affected tasks and offers the consistent-source action. Finish unsaved
work and explicitly confirm source closure when offered; the UI never silently
closes a running source. The destination gets an independent profile identity
and data directory. Copying does not overwrite or restore the source.

Source configured build/mode describe next-launch configuration, not the
physical source process. Original source mode is unverified when the owner
receipt does not retain it; observe it separately. Target build/version and
requested mode come from the retained operation. Choosing an earlier executable
does not undo data migration or restore profile bytes.

The checkpoint disclosure separates copy completion, published profile identity,
account identity, authentication usability and independent storage writes.
Publication proves neither a usable login nor independent storage divergence.
Account, authentication and storage checks remain unverified until independently
observed for the exact source/copy/build/mode pair. Source and synthetic fixture
checks are not real-account portability evidence.

After a failed launch or interrupted reply, reopen the dialog and inspect the
retained original operation. Reload and operation selection only read history.
Continue the returned action with its original operation ID; reconcile uncertain
results before any further effect. A failed operation stays visible. Do not
prepare another copy or replay closure merely because a reply was lost.

### Convert an existing task

Right-click a managed browser heading or tab in the left rail to choose **Relaunch with CDP** or **Relaunch without CDP**. The tab actions button and browser mode menu offer the same controls. Review applies to the entire shared browser, including its other tasks. A successful explicit replacement preserves the logical task, durable profile and original handoff; it changes the physical browser process. Review the affected tasks before selecting relaunch. Unsaved page state and downloads may be lost; unknown URLs and uncertain website submissions are never replayed.

A confirmed mode change restarts the same profile, retains its tabs and session names, and updates every attached task to the replacement process. After exit, the old PID and desktop assignment are historical records, not reasons to refuse the replacement. Use Stock Google Chrome or configured Chromium StealthCDP. If a retained executable points to Chrome for Testing, select an approved build before relaunch and check profile compatibility.

The same durable handoff also survives several completed mode changes without being reopened between them. Rejoining requires a continuous recorded replacement chain and the exact current published process; missing or ambiguous history remains refused. An existing invitation keeps its control epoch and does not acquire human control merely by reconnecting.

Fullscreen Native handoffs also show a **CDP on/off** control in the top row. Switching it opens the same whole-browser relaunch review; it does not immediately restart the browser. Unverified mode stays unavailable. An interrupted conversion resumes its original operation, and completion reconnects the original handoff. Retained mode targets refresh only activity and expiry timestamps; process, profile, task, tab, target, desktop and concurrent-state changes remain guarded. A confirmed graceful relaunch returns only that viewer's own Native control before closing with the current agent epoch. The existing viewer rechecks CDP mode and rejoins the same durable handoff after a verified change. Its invitation follows only the exact completed mode journal and current launch custody; passive invitations remain passive. Native Remote View and Agent Browser must both include this integration.

If the exact original browser exits during a pending graceful conversion, reopening the same handoff shows its existing recovery controls without connecting a desktop or taking input control. Choose **Reconcile operation** to continue the original approved conversion. Opening the link alone never launches its replacement.

A valid retained CDP-free handoff also recovers an ordinary browser exit using the same profile and task without enabling debugging. Recovery does not reconstruct unsaved page state or replay CDP navigation.

Conversion qualifies the replacement's exact process, requested mode and Native
window without injecting input. Selective agent input remains independently
governed and may be unavailable. Reopening the durable handoff reconciles an
already-dispatched conversion through its original operation without relaunch.

MCP uses `browser_command` with `taskId`, action `mode_convert`, and params containing `operationId`, `mode` (`cdp` or `cdp_free`) and `choice`. Start with `prepare`, then select an offered action. CLI accepts `agent-browser --json mcp mode-convert '{"taskId":"TASK","operationId":"mode-one","mode":"cdp_free","choice":"prepare"}'`. HTTP uses `POST /api/command` with action `browser_session_mode_convert`, the exact `sessionId` and owner `sessionName`, and the same operation fields.

A mode change keeps the desktop and generation of an existing Native handoff. If that desktop is unavailable, inspect the original mode operation. Once the same assignment is available and the operation reports `launch_absent`, confirm `relaunch` on that operation.

Mode-operation inspection and preparation do not read the page and remain available during an interactive human handoff. Confirmed lifecycle choices still verify the original process and affected tasks; unconfirmed relaunch does not release human control.

For an operator-requested restart of a stuck managed browser, use the same `mode_convert` operation with its current mode, including when several tasks share that browser. Inspect `mode`, then prepare one stable `operationId` with that mode and select `relaunch` with `ownerConfirmed: true` under the operator's existing authorization. This keeps the profile, logical tasks and handoff bindings while replacing the process; it does not toggle CDP or replay website actions. After completion, use `browser_continue` to verify the retained task and page. If the reply is lost, inspect or reconcile that same operation. Ordinary `browser_close` remains task-scoped; browser-scope close preserves peers and is not the restart path for a shared browser.

If the task has no tab (`mode_operation_tab_missing`), create one through `browser_tab` with `operation: "new"` and a stable `tabKey`, using `about:blank` or an explicitly requested read-only URL. This rejoins the verified browser without removing profile data. Then prepare the restart with the same operation ID. A recovery tab is a new action; it does not resolve or replay the original uncertain action.

Keep the operation ID after an uncertain reply and select `reconcile`; do not issue another close/open sequence. Close prompts offer focus, graceful retry and consequentially confirmed force close. Native screenshots and input remain separate from authentication proof. Conversion and bounded recovery are qualified in isolated synthetic Native workflows. Installed Native qualification remains separate; source acceptance does not prove installed behavior.

Select `pause_and_relaunch` to hold the operation in `paused` before closing
anything. Affected tasks stay fenced against page and Native automation. Later
select `relaunch`, confirming when the returned action requires it, or cancel
the pause. There is no automatic timed restart. Immediate relaunch is separate.
To cancel conversion at a close prompt, the owner sends Escape and rechecks the
exact live original process and Native window before releasing the operation.
A lost input reply or failed readback keeps custody. Inspect the original page
before continuing; input delivery alone does not prove a page or dialog result.



Inspect the original operation after a failed launch. Copy readback separates
`copyComplete` and `profilePublished` from `launchStatus` and `destinationTask`.
For `launch_absent`, explicitly confirm `retry_launch` or
`finish_without_opening`; the latter retains the published independent copy.
Mode `launch_absent` offers confirmed `relaunch` or `restore_previous`.
A confirmed `restore_previous` also handles an interrupted `closing` or
`close_prompt` after fresh proof that the exact original process exited. It
restores the previous mode without first launching the obsolete requested mode;
a live or unverified original remains held.
A launched replacement with unavailable Native readiness reports
`replacement_pending`; confirmed `restore_previous` selects the original mode
through the same operation. Unknown launches and copy `launch_pending` first
`reconcile` the original operation and exact task. Never repeat the copy or
blindly launch again. Restoration preserves requested-mode history, reports
its effective mode, and does not replay uncertain website submissions.

An already published replacement is a completed physical outcome even when the
final operation-journal write was lost. A restore request then seals the original
operation and reports `mode_operation_already_completed`, preserving the current
browser. Start a new explicit conversion to select another configuration.

To find retained work after reload, send `choice: "inspect"` through the same
`mode_convert` or `profile_duplicate` route. Omit `operationId` to list matching
operations, or include it for one retained operation. Mode lookup requires the
exact task; profile-copy lookup binds the source profile and optional exact
task. The read-only `agent-browser.browser-operations.v1` response includes safe
operation IDs, kinds, task/profile/browser bindings and supported actions. It
never closes, launches or copies a browser. Select the original operation before
continuing; multiple matching copies require an explicit selection. A busy
response identifies the active operation instead of admitting a replacement ID.
The rail reads this owner state when reopened, without persisting profile paths
or credentials in client storage. CLI JSON requests use `choice: "inspect"`
with `mcp mode-convert` or `mcp profile-duplicate`; HTTP uses the same existing
owner actions at `POST /api/command`.

Inspection returns at most 256 matching operations after task/browser filtering,
with the exact active operation and pending work first. `historyTruncated`
reports omitted retained history. Supply a known `operationId` for exact older
readback; inspection and selection still have no browser effects.

Native capture returns PNG image content to MCP agents. Its default tile is bounded to one million pixels. Read `region`, `windowBounds` and `partialWindow`; request an explicit region for remaining pixels. A tile is not represented as a full-window screenshot.


### Browser build selection

The rail menu's **Choose browser build** reads available executable versions,
profile-data version and compatibility uncertainty. Build family, version,
profile and CDP mode remain independent. Family and older-version warnings are
advisory; explicit confirmation cannot make a missing or changed executable
usable. Select the actual native executable, rather than a shell launcher.

MCP: discover `browser_build`, then call `browser_command` with action
`browser_build` and `params: {"profileId":"PROFILE","choice":"inspect"}`.
An optional `taskId` binds the profile to that task. CLI:
`agent-browser --json mcp browser-build '{"profileId":"PROFILE","choice":"inspect"}'`.
HTTP uses `POST /api/command`, action `browser_session_build_select` and the
same fields. Discovery returns opaque `selection` fields (`buildId`,
`expectedSha256`); copy those fields into the consequential request. To review
another installed build, include an absolute `executablePath` in inspection.
Inspecting does not close a browser or modify its profile.

On Linux, if a profile's selected executable has disappeared, launch preflight reports
`browser_build_unavailable` before creating a new launch claim. Inspect
`browser_build` for that exact profile. Its `recovery` object identifies
`selected_executable_missing` and offers supported installed replacements in
`options[].cli`, including ChromiumQ from its current ready manifest. The
structured command contains an executable and an argument array; pass arguments
separately rather than interpolating them into a shell command. A retained task
uses the existing explicit `remote-view open` recovery route with
`--runtime-profile`, `--browser-build` and `--session-name`, so retained metadata
does not require the inactive-profile selector. Inspect the original outcome
before executing a choice. Browser replacement remains explicit and preserves
the profile and retained tasks through the normal ownership checks; it never
replays uncertain website actions. Authentication and Native viewer readiness
still require their own observations.

For an inactive profile, use `choice: "select_for_next_launch"`, a stable
`operationId`, selected build fields, `mode: "cdp"` or `"cdp_free"`, and
`ownerConfirmed: true`. This atomically records the pin, mode and receipt.
An omitted mode on later `browser_open` inherits that profile's selected mode;
an explicit mode wins. To open exactly that selection, use `choice:
"open_selected"`, the same profile and selection operation ID. MCP also
requires `serviceName`, `agentName` and `taskName`. It opens a stable task at a
blank page. Read active tasks and `currentSelectionOperationId` through
inspection after a lost reply or reload; do not replay a website submission.
A changed pin, executable bytes or profile must be reviewed again. Generic
MCP `browser_open` can bind `buildSelectionOperationId` for the same guard.

For a running original, prepare the existing `mode_convert` operation with
selected build fields and an independent mode. Confirm only after reviewing
affected tasks and migration risk. Recovery retains that operation ID:
`select_build` chooses another reviewed executable without launching it;
`relaunch` launches after proven absence. `restore_previous` selects the
previous executable and mode when available. It does not restore profile
bytes. Unknown process state remains fenced; never run another browser
against the same writable directory.

For duplicate-and-test, prepare `profile_duplicate` with selected build fields
and mode. Source preparation uses its configured build. The destination pin
and mode are published with the independent copy. Failed launch retains that
copy; reconcile, then retry or confirm `finish_without_opening`. After finishing,
select another build for the destination profile and explicitly open that
selection. This reuses the exact published directory without copying again.

Profile readability, copied cookies, credential-store availability and usable
authentication are separate evidence. A newer build may migrate files; an
older or different build may fail to read them or lose login. Prefer an
independent copy for testing. If login is lost, stop account actions and sign
in explicitly in the chosen browser. Never weaken encryption, export keys or
replace credential stores to manufacture portability. Inspect another build,
use a confirmed original, keep the copy without opening, or cancel.

### Inspect a retained task

Use `browser_command` with `taskId` and `action: "task_briefing"`, or
`agent-browser --json mcp task-briefing TASK`. Both return the same compact
briefing from existing owner stores without starting a daemon, opening a
browser, navigating, focusing, taking control or acknowledging human use.

The briefing includes exact retained profile/browser/target identity, original
caller-supplied goal attribution, last recorded verified navigation, recorded
artifact references, pending human assistance and original uncertain operation
IDs. Retained context is not a live page observation or proof of task completion.
Missing evidence stays missing; ambiguous legacy lane requests are excluded.
URLs, page bodies, artifact paths and credentials are omitted. Artifact references
recorded by `browser_artifact` describe completed operations, not continuing file
availability. Older artifacts without recorded references remain unknown.

When available, the briefing also shows the effective tab inactivity policy,
its source, and the qualified deadline. Current retention holds identify their
scope, reason, available expiry, and recovery action. The last retention
observation describes a previous owner maintenance pass.

Software clients can use `getTaskBriefing({baseUrl, taskId, headers})` from
`@agent-browser/client/task-briefing`. Its authenticated read endpoint is
`GET /api/browser/tasks/{encoded-task-id}/briefing`; supply the existing dashboard
session cookie in the request headers. The helper rejects redirects and identity
mismatches without retrying. A task retains at most 256 artifact references;
new capture/download requests fail before browser effects when this capacity is full.

Backend clients can use `@agent-browser/client/teaching-evidence` and
`@agent-browser/client/teaching-evidence-http` for exact scoped A/V evidence,
selected isolated narration import into Speech Saved custody, explicit ranges
of at most five minutes and reopening original transcript operations. See the
[teaching evidence guide](docs/src/app/teaching-evidence/page.mdx). Source, timing,
recognition uncertainty and protected stop/resume gaps remain explicit. Persisted
references are rechecked against Speech Saved provenance before transcription
or transcript release; exact browser task IDs may be up to 4,000 characters.

### Draft a SiteGuide from a demonstration

An agent first interprets authorized video and selected narration, then prepares
a useful evidence-linked SiteGuide candidate through the existing candidate model.
Use `inspect_guide` or client `inspectTeachingDraft` to inspect typed parameters,
routines/playbook, observed facts, inferred intent and unresolved questions.
Drafts remain inert and cannot execute. See [teaching drafts](docs/src/app/teaching-drafts/page.mdx).

### Recover original task operations

Addressed MCP navigation, click, fill, screenshot and eligible single page commands
accept a stable requestId (1–128 ASCII letters, digits, underscore, period, colon
or hyphen). Identical requests return the original operation; changed arguments
conflict before dispatch. Inspect with browser_command action task_operation and
params.requestId, CLI agent-browser mcp task-operation TASK REQUEST, or
getTaskOperation from @agent-browser/client/task-briefing.

The software helper reads authenticated
GET /api/browser/tasks/{task}/operations/{request} with the existing dashboard
cookie. Pending/uncertain operations require observation; owner acknowledgement
is separate from site completion. Configured active-history capacity archives completed operations before extending;
original history and duplicate protection remain available. Unsettled records
that fill the configured maximum return an actionable capacity refusal. Continuation observes the retained current
target or returns intervention for lost/changed state without navigation restore.
Legacy unscoped CLI effects and Native/Auth journals retain their own contracts.
Operation-backed screenshot references require availability readback before reuse.

### Review teaching candidates

@agent-browser/client/teaching-review edits/reopens immutable SiteGuide child
revisions and records existing authenticated operator decisions against exact
content. The receiver supplies trusted decision and per-evidence access readers.
Opening, proposed interpretations and schema validation create no approval.
Accepted procedures remain available when source media expires; each frame or
transcript has its own access state. Ordinary reuse remains disabled until
separate review and fresh-repeat qualification. See the
[teaching review guide](docs/src/app/teaching-review/page.mdx).

### Native challenge assistance

Native completion errors retain the original request ID and a safe diagnostic cause. Inspect that original; a diagnostic cause never permits replay.

The opt-in static image profile supports one 3×3 bus-selection round. It requires a provider with `captcha_solve`, exact configuration reference `agent-browser:remote-view-native-image-static-3x3:v1`, and owner-verified site policy explicitly listing that provider. An empty provider list does not enable image input. Request `native_capture` with registered action `hcaptcha-image-grid-3x3-v1`, reason from the actual returned image, and submit only returned candidate IDs through `native_input` `imageAttempt`. The owner derives coordinates and enforces the original frame, task, window, control, policy and cumulative attempt budget. At most four tiles and Verify are allowed within the new image profile's 60-second bound. Checkbox limits remain unchanged. Dynamic, ambiguous, unsupported or uncertain cases require assistance; a fresh image does not renew a spent attempt.

A separate two-round profile uses `agent-browser:remote-view-native-image-static-3x3-two-round:v1` and registered action `hcaptcha-image-grid-3x3-two-round-v1`. It permits at most two complete static grids under one original task and 60-second deadline, with at most four tiles plus Verify per round and ten clicks overall. It requires its own explicit provider/site-policy grant. `imageAttempt` also requires `originalRequestId`: the first input uses its own request ID; later input retains that original while using a fresh observation and candidate IDs. The owner requires all nine image interiors to change, retains the same physical/control/policy/region context, and refuses partial, loading, rejected or ambiguous progress. Each operation result remains immutable. `createNativeImageRoundsChallengeClient` from `@agent-browser/client/native-image-challenge` supplies the current `roundIndex` to its selection callback and preserves the original remaining deadline. A fresh capture or task cannot continue a spent original.

Linux image captures carry an owner-minted elapsed clock bound to the current boot. Evidence age and the original 60-second deadline use that clock, so wall-clock corrections cannot make a fresh capture appear future-dated or renew its budget. Wall `observedAtMs` remains diagnostic. Changed boots or clock domains, future elapsed readings and expired evidence stop automation; legacy receipts and unsupported platforms retain strict wall-clock checks. The client uses an elapsed receiving timer (`steadyNow`, default `performance.now()`) while `now` and callback `deadlineAtMs` remain wall-clock projections. Selection callbacks receive `timeoutMs` as an elapsed maximum and must obey `signal`; the wall deadline cannot extend that duration. Neither clock metadata nor a fresh capture grants another attempt.

Full-window image evidence remains the default. For a fresh complete puzzle region, supply `imageCaptureScope: "complete_puzzle_region"` and `region` before capture, or configure the image client's `captureRegion`. The owner must find the complete prompt, brand, nine cells and Verify inside that region. The original region and hash remain unchanged through input, alongside full-window identity and geometry fences. Partial-window metadata stays honest; regional puzzle evidence never proves whole-window clearance. Independent clearance and protected-site checks remain required.

Image expiry errors may include `observationClock` with a validated reason, observation and validation timestamps, and age. These diagnostics distinguish a future timestamp from evidence older than 60 seconds. Inspect the original operation; the error does not permit replay.

Use native_capture with classifyChallenges for bounded same-frame OCR. The challenge-assistance client supports a bounded passive wait or one registered checkbox attempt per task, with owner-verified policy, provider capability and current Native evidence. Automatic origin qualification requires an existing verified CDP task; CDP-free tasks use human assistance. Known hCaptcha OCR variants require strong same-frame branding and registered checkbox geometry; uncertain text requires assistance. Pending or uncertain input never permits replay. Clearance and protected-site admission require independent checks. Human assistance reuses the original opaque handoff and explicit Native takeover/return. See the [challenge assistance guide](docs/src/app/challenge-assistance/page.mdx).

### Clarify teaching candidates

Prepare a useful draft first, then use @agent-browser/client/teaching-grilling
for source-linked dependency-ready questions and authenticated operator answers
in the existing versioned candidate. Recommendations are not consent; ordinary
review and fresh-repeat validation remain required. See the
[teaching grilling guide](docs/src/app/teaching-grilling/page.mdx).

### Repeat reviewed reports

Use existing routines and public browser controls to run the reviewed report for
new dates. The receiving application independently verifies report identity,
dates and actual CSV bytes before `recordFreshRepeat` retains its proof.
`promote` rechecks that proof, explicit operator review and any clarification
answers before selecting the reusable version; the previous accepted bytes stay
unchanged. Stored labels remain inert in stock MCP. See the
[report repeat guide](docs/src/app/report-repeat/page.mdx).

### Service-owned authentication waits

An owner service can keep an existing task and browser alive while waiting for
a person, without page polling or changing explicit leave-open preferences. The
MCP `browser_retention` tool acquires, renews and releases one stable claim bound
to the exact task, browser and PID. `ttlMs` is 1–300000; renew with the original
`generation` receipt. The service owns renewal and terminal release. Claims
survive owner restart, expire without renewal and cannot be reacquired after
release. Explicit task close remains terminal. Retention grants no page input,
control takeover or credential authority. See [retention](docs/src/app/browser-retention/page.mdx).

## Local repository validation

Use `pnpm validation:select -- --base <ref>` for the complete changed slice.
Unknown paths are explicit coverage gaps, not a passing broad result. Set check
configuration before planning; source-bound evidence hashes the effective check
environment without exposing raw values. Local
checks satisfy the operator CI cost policy; hosted CI stays disabled. The
[local validation guide](docs/agents/local-validation.md) describes selection,
private per-check receipts and explicit-source synthetic Auth preflight. This
repository tooling does not merge, deploy or authorize live browser effects.

## Teaching from the workspace

Agents can find a working procedure before opening a browser. Call `browser_discover` with `{"category":"playbooks","site":"https://example.com","task":"Export the warehouse overdue receivables report"}`. The result contains the current instructions for that site, ranked by the task description. Choose the matching goal and follow its steps in the browser. The client equivalent is `findProcedures(site, task)`.

In **SiteGuides**, choose **Inspect instructions** to edit steps or restore an earlier revision. Choose **Reteach this procedure**, return to its site and select **Reteach** on the browser rail. The working revision stays available during recording and interpretation. Clear demonstrations update the working revision automatically. If the recording leaves a material contradiction unresolved, choose the working or recorded instructions. When the recording does not identify the site, enter its URL once so agents can find the guide.

For the physical discovery test, set `AGENT_BROWSER_BIN` to the candidate executable and `AGENT_BROWSER_TEST_AGENT_MODEL` to an installed local Ollama chat model, then run `pnpm test:taught-guide-discovery`. The test starts a private loopback site, real Chrome, a fresh model conversation and a fresh MCP server. It verifies the downloaded report against the selected procedure’s assigned source.


Select a live tab and choose **Teach this site** in the browser rail. The
dashboard keeps the selected desktop visible and prepares its native Remote
View recorder. Narration uses the selected microphone or system default.
Approve the microphone prompt on first use. If capture fails, choose **Retry
microphone** or **Record screen only**. The dashboard remembers the choice.

Demonstrate on that desktop, including its other tabs and popups. Use the rail
to mute narration or stop. **Recording saved** confirms that Remote View
finalized the media and Agent Browser attached its video and optional narration
to the teaching draft. The draft retains its starting tab and site. Operators
can teach a live browser even when inventory lacks a managed task label.

SiteGuides shows the newest 50 teaching jobs. Choose **Older teaching jobs** to browse earlier demonstrations. While the library is open, only visible jobs still processing refresh automatically. Interpretation runs one job at a time per teaching store and resumes queued jobs after a restart. When a reteaching question identifies a disputed step, your answer applies to that part of the procedure. The other improvements are retained.

Stopping a dashboard teaching recording automatically queues a background job.
You can leave the dashboard. SiteGuides shows **Processing**, **Needs your
answer**, **Ready for agents**, or **Failed** with **Retry**. If the agent
asks which procedure to follow, answer the question in SiteGuides. Retry uses
the same saved media. A completed guide becomes available to agents immediately.

For dashboard interpretation, configure the backend’s vision-capable chat gateway
with `AI_GATEWAY_URL`, `AI_GATEWAY_API_KEY` and `AI_GATEWAY_MODEL`. Install
ffmpeg and ffprobe for the visual timeline. Narrated recordings also require the local
OpenAI Whisper `whisper` executable and its `turbo` model. Source video and
audio stay in the private service directory. The interpreter receives
timestamped images and the transcript. A gateway or transcription failure
appears on the saved job with a retry action.

### Manually staged teaching candidates

The installed teaching support uses Node 18 or later and ffmpeg to consume
bounded visual samples from authorized finalized video. The configured chat
gateway receives those images and all selected human transcript segments. Its
teaching request has no browser tools and can only produce an inert draft.
Missing gateway configuration leaves interpretation unavailable. The first
useful draft precedes focused questions. Review exact content, retain its
confirmation receipt, and run a distinct fresh repeat through the existing
receiving verifier before accepting an immutable revision. Failed candidates
preserve the previous accepted guide. Unknown operations retain their original
references and must be inspected before another submission.

Installed/source-free checks and synthetic fixtures establish implementation
behavior. Real narrated teaching and authenticated profile-copy experiments
remain separate acceptance work.

### Private SiteGuides support configuration

Set `AGENT_BROWSER_SITEGUIDES_CONFIG` on the backend to an absolute, owner-owned,
non-symlink JSON file with mode0600. Its `schemaVersion` is
`agent-browser.workspace-siteguides-host.v1`; `candidateDirectory` identifies
the existing private candidate store. Optional `sources` maps descriptive keys
to existing scoped Remote View recording-reader selections, URLs and private
`tokenFile` references. Each selection binds the original task, finalized
recording and selected narration. Optional `speech` configures the existing
Speech adapter and its private token file. `freshRepeatReceipts` resolves exact
receiving-verifier references to its immutable private receipts. These are
server-owned settings; callers cannot supply paths, actor authority or tokens.

Use the existing recording-access and Speech owner contracts when provisioning
those bindings. An empty configuration does not make recordings or verification
available. The `AI_GATEWAY_URL`, `AI_GATEWAY_API_KEY` and `AI_GATEWAY_MODEL`
settings are shared with existing chat configuration; teaching uses a separate
inert request with no browser tools. Keep configuration, tokens, transcripts,
recordings and actual account evidence outside the source repository.

Convenience `mcp browser-native` loginControls/loginTarget calls are refused before transport. Use journaled public MCP `browser_command` and the retained saved-login SDK.

### Cross-boot task retirement

Discover browser operation `task_retirement`, then use `browser_command` with the original `taskId` and `params.choice`: `inspect` freezes an opaque `ownerBindingRef`; `retire` requires that ref as `expectedBindingRef` and a stable `operationId`; `status` reads the same operation ID after task removal. On an uncertain reply, inspect status before taking any further action.

This Linux operation retires only exact original local metadata after the owning service verifies cross-boot process loss, profile vacancy, original launch custody and clear agent control. Missing proof, PID reuse, a changed generation or unresolved input keeps the task held. It sends no process signal and proves neither provider cleanup nor authentication. Historical routes without a previously frozen ref require qualified recovery rather than invented proof.


`helper.loginRecovery.reconcile({requestId})` observes and reconciles the same original owner attempt without dispatching credentials. `recordFailure` forwards qualified caller observations to Auth completion and independently reads the settlement; it preserves unknown input history and never grants retry permission. `prepareFresh` may ask Auth to prepare a distinct challenge only after a settled business failure, with the same explicit account and receiving scope; Auth still owns current target readiness, permission and any subsequent private use. A running or changed original remains held. No clock is synthesized by this helper.


`verifyLoginAccess` composes the existing independent application readback with original Auth request and completion reads. The intended account and any required organization must match the exact addressed browser binding. Receiving-provider origin and application origin remain distinct. Auth completion is caller-observed bookkeeping, not independent identity proof; receiver settlement is reported separately. Closed source tickets, filled fields and provider sign-in cannot complete the workflow. No verification call writes credentials or completion.


`discoverLoginReadiness` checks supported Auth capabilities and source metadata before manual unlock. A signed-out extension does not imply unavailable private-source recovery. Credential readiness means uniquely selected metadata, never private-use authority. A hidden owner permission view is visibility unavailable, not an absent grant. Trusted host compositions may use `createLoginDiscovery` with an already authorized scoped owner reader; this neither broadens access nor renews an expired request.


`resumeLoginContinuation` extends only an existing private record’s `loginContinuation` namespace, through the existing store lock/load/save interface. Preserve its Native episode, exact caller and browser bindings, requested account/organization and unresolved attempts. Fresh Auth reads and independent verification decide the outcome; a stored success flag never does. Equivalent progress is coalesced across resumes. Notification intent is persisted before the optional callback, and callback acknowledgement is not human delivery; an unknown notification is not blindly resent. An injected trusted Wake reader normalizes its supported receipt: registered/held is not ready, readiness requires the exact armed intent and ready monitor, and cancellation remains a separate cleanup obligation.


The local pre-push gate uses the existing validation selector to run the public login workflow checks for relevant committed changes. It requires clean current source and rejects unknown coverage or failed checks. Enable it for one checkout with `git config --local extensions.worktreeConfig true` and `git config --worktree core.hooksPath .husky`; peer checkout settings and hosted CI remain unchanged. This focused source check does not replace full required validation or grant merge/install authority.


For a Native control observation, pass the addressed browser task ID rather than the Auth caller ID: the progress summary returns a read-only `browser_command` / `task_briefing` action. Missing binding is explicit as `addressed_browser_task_required`. Continuation preserves sanitized incomplete verifier categories, evidence, qualification and supported next reads. Broad executable, dependency and selector changes select the workflow and gate checks as well; the gate is not duplicated inside the tooling aggregate.

### Optional command latency diagnostics

Select one phase with `AGENT_BROWSER_LATENCY_PHASE` and configure the supported StableTime client with `AGENT_BROWSER_LATENCY_STABLE_TIME_CLIENT`. Returned `latencyPhases` stay outside command fingerprints and appear in operation data, including supported failure envelopes. Sampling adds clock-client overhead and cannot qualify ordinary command speed. Missing configuration, helper failure or unqualified time produces an unavailable sample without replacing the browser result; each helper exchange is bounded to five seconds. No selected phase means no added time-service call. Service-observation brackets include delivery overhead and bound actual operation elapsed time only from zero to their upper bound.

Artifact reference admission uses optional `maximumArtifactReferences` in the same live task-operation capacity policy (default 256). Capacity status reports `artifactReferenceCount` and `artifactReferenceLimit`; raise the limit on the retained task before another capture. Existing originals remain available. Completed file effects always retain their completion metadata, including if another caller lowered the budget during capture. Updating this admission budget does not delete artifacts or expand destination permissions.

### Native freshness time

Native checkbox, login and image input uses owner-minted StableTime `serviceTime` evidence with service measurement bounds, epoch and counter continuity. Guest wall/boot clocks do not establish freshness. Existing age budgets remain 10 seconds for checkbox/login and 60 seconds for image input. Expired evidence, excessive uncertainty, changed time domain and helper/service failures have distinct recourse. Legacy unqualified evidence requires a fresh supported `native_capture`; original uncertain input is never replayed. A timing failure remains visible in `timeQualificationFailure` on a capture, while freshness-dependent input pauses. Ordinary CDP and read-only task inspection continue.

`AGENT_BROWSER_STABLE_TIME_CLIENT` selects an absolute supported client configuration (default `~/.local/share/stable-time/client.json`); `AGENT_BROWSER_STABLE_TIME_BINARY` selects its executable. Workstation and generated development installations use their generation launcher by default. Standalone callers default to `stable-time`. Credentials remain inside that private supported client. Each helper exchange is bounded to five seconds. Helper/configuration failure is not proof that the StableTime service is down. No local host-counter bridge or guest-clock extrapolation is used.

### Running job deadline evidence

Running job readback may include `deadlineEvidence.state: "unqualified_legacy_start"` and `automaticTerminalization: false`. Legacy guest-clock timestamps cannot prove elapsed execution time and no longer cause automatic terminalization. Inspect the exact original job with `agent-browser --json service jobs --id JOB`. Active-owner cancellation and positive process-exit reconciliation keep their existing proof requirements; inspection does not authorize replay. Persisted qualified deadline auto-finalization is not implemented by this change.


Finite handoffs and new Auth/challenge deadlines retain a trusted service-time origin. Ordinary status and original completed-result replay remain available during time-client failure. Legacy finite handoffs require an explicit owner-reviewed `set_link_lifetime` on the same handoff; neither inspection nor an outage extends permission. A finite link whose deadline is not qualified reports `time_unqualified`, not expired. Explicit inspection returns `timeError` and typed `timeRecovery` without recording another refusal occurrence. Returning an existing authenticated viewer's own control remains available without renewing the link. First qualified handoff retention publishes runtime schema 8 atomically; older readers must refuse that database.

Profile recovery/reset plans keep their sealed absolute deadline. New defaults use trusted service time; apply requires the entire current time interval before the deadline. An overlapping interval is uncertain; only a lower bound at or beyond the deadline proves expiry. Authenticated, sealed completed receipts replay before time-client or current-route availability checks. Repairing time qualification never renews the plan or permits replay of unknown input.

Cold runtime startup uses a persistent kernel-owned admission lock. A healthy exact warm continuation bypasses unrelated cold admission. A legacy marker's age never proves its owner absent: preserve live or unqualified ownership and use the reported startup diagnosis/replacement plan rather than deleting markers or killing processes.


Approval transport failure (`auth_parent_unavailable`) is not an authorization denial. Inspect the original Auth request and its `approvalDelivery` cause through the existing authenticated helper. Repair its operator notification connection, then call `receive_credential_approval` with the same `requestId`. Auth retains idempotent notification delivery and the operator decision; valid current permission does not require reapproval because transport failed. Preserve pending and uncertain input without creating a replacement request.


For a configured CDP-free Auth Receipts route, `browser_command` with
`action: "native_paste_target"` returns the current native window binding to
the Auth owner. This is a read-only metadata action. Auth and Remote View
deliver the approved password privately. Use native input for focus and
submit only after acknowledged paste delivery.
