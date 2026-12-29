# Supervised browser commands

The trusted supervisor binds each session to a profile. Apply the validated
Policy to the shared runtime. Only a trusted operator can call configure.
For ordinary sessions leave the CLI socket unset for full native behavior.
The optional ordinary callback is for trusted hosts that keep a session
open across changes. It must stay bound to that session.

For protected operation call serve on the bound page thread with an absolute
Unix socket in a fresh private directory and a stop event. Supply the socket
to the agent process through AGENT_BROWSER_SANITIZER_SOCKET. Keep the raw
browser, native daemon, debug port, profile, operator viewer and other tools
outside agent access. A process with unrestricted access to the host can
ignore its environment. Refuse admission unless the supervisor controls
these channels. Keep the private directory and socket path session-specific.

The wire format is one newline-terminated JSON array of CLI strings and one
JSON reply per connection. Only a result or a refusal crosses this boundary.
A refusal or timeout cannot establish whether a prior action took effect.
Do not automatically repeat the action.

Run `agent-browser mcp serve` with that socket and without routing flags
to expose the bound browser-tool catalog. The host can attach a retained
observation source to this session.
For a private supervised dashboard backend, set `AGENT_BROWSER_DASHBOARD=1`,
`AGENT_BROWSER_DASHBOARD_BACKEND_ONLY=1`, the absolute private Unix listener
at `AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET`, and the authenticated ingress
username at `AGENT_BROWSER_SANITIZER_DASHBOARD_AGENT`. The backend exposes
the existing `POST /api/exec` on its private listener and uses the same
admission and delivery checks. Node client evaluation is available through
the gateway when integration is disabled.

## Supervise a disposable task from Open to Close

Use `supervisor.Supervisor` in the authenticated shared service for an
installed disposable seat. When running inside Sanitizer, pass its live
`management` object and the production redemption `endpoint`. The host uses
the production broker and checks its Agent Browser connection record.
This path needs no ASBA inventory. A compatible installation still needs a
bound page and a successful protected delivery.

For inventory-managed deployments, pass `broker`, `inventory` and `generation`
together with the endpoint. Both applications must appear in the inventory.
Never combine the two modes or fall back after failed checks.

Pass the pinned operator
peer, admission, isolated process launchers, Codex executable, installed CLI,
settings and delegation journal from that same owner. Do not infer ownership
from a socket name. The browser owner returns a `BrowserLease` with the
Playwright page, a live process and target verifier, authorized page scope,
ordinary operations and an exact close callback.

Run `supervisor.serve(seat, stop, ready=ready)` on the browser thread.
Check `agent-browser sanitizer status` before Open to read installation
health. Tab policy stays unresolved until Open. Replacing the production broker or changing
the admitted inventory fences the session. Stop the listener and retire the seat before
admitting the replacement. Direct operator settings remain available from
the owner’s independent settings service.

After authentication, operator adapters on other threads use
`supervisor.dispatch(operation)` with a trusted local function. Inside that
function read `owner.operator_session()` for OperatorStatus and the Codex
frontend, or `owner.selection(epoch)` for ViewerSelection. Validate the
actual selected browser and tab against the authenticated surface on every
request. Obtain the epoch from the viewer lease owner and advance it on
selection change or reconnect. Compare a fresh selection before publishing
a preview. Keep page keys and session objects private. The Codex turn
listener uses `supervisor.frontend()` and independently checks the process
peer. A timeout leaves the outcome unknown. Do not repeat a mutation.

The lower-level lifecycle is available for browser owners with their own
composition. The authenticated supervisor supplies a fresh, private `XDG_RUNTIME_DIR`
for one isolated client seat and constructs `Lifecycle(Admission(...),
launch=..., isolated=...)`. The enrollment binds the application, executing
agent, task key, expected initial URL and stable disposable profile before
any request can launch. Supply a positive isolation check that covers the
original browser, native access paths and the seat's runtime namespace. Keep
the command route under supervisor control and unreachable from other seats.
A shared Unix UID alone does not establish agent or operator identity.

The browser owner runs `lifecycle.serve(runtime_directory, lifecycle, stop)`
on its owning browser thread and waits for readiness. The listener lives at
`ab-san/task.sock` inside that private runtime. Keep the runtime, owner state
and browser custody separate from other seats. Agent Browser resolves the
transport from that standard runtime directory. Neither the CLI command nor
the MCP client supplies a socket, service grant, debugger endpoint or profile
policy. Retire the isolated runtime when the seat ends. If the listener fails
while the seat still exists, its enrollment continues to fence native startup.

The trusted `launch(admission)` callback uses the browser owner's disposable
launch path and returns a `BrowserTask` with its bound `Session`, stable
`TaskIdentity`, live owner verifier and scoped close callback. Use that exact
profile with the owner’s existing settings store. Keep browser credentials
and processor grants inside the supervisor. Revalidate the original process,
browser, tab, target and profile in `verify()` throughout the task. The close
callback reports success only after reading back release of that exact task.
The launch owner retains responsibility for any partial launch that fails
before returning the task. An ambiguous launch or close is fenced against a
second effect. A fresh seat requires a new owner admission.

The ordinary session callback supports `["get", "page"]` returning the current
`{"url": str, "title": str}` and `["get", "url"]` returning its current URL.
These are target-bound reads. Protected Open and Continue process the same page
fields through the session’s current protection and publication checks.
No page observation bypasses the current policy when the processor is down.

For CLI, use `agent-browser --json open URL`, `agent-browser --json continue
TASK_ID` and `agent-browser --json close TASK_ID`. Use the returned task ID as
the continuation identity. For MCP, use the existing `browser_open` with the
enrolled disposable request, then `browser_continue` and `browser_close` with its
`taskId`. Use the same `taskId` on snapshots, text, markup, screenshots, clicks
and `sanitizer_status`. The managed tool catalog is limited to these approved
task operations and other bounded page reads. Use `browser_command` with
`action: "evaluate"`, `params: {script: "..."}` and the enrolled `taskId` to
evaluate while integration is off. The same MCP tool works in an already
admitted supervised session without a task ID. The gateway checks current
policy before execution and again at delivery. Capture references are fresh
and task-bound. A refusal cannot resolve an earlier action's outcome.

For local qualification, set `P319_CLI` to the exact offline-installed launcher
and import the supervisor modules from the same package. Run
`python3 -m unittest -v test_lifecycle` with the synthetic Chromium and
Sanitizer prerequisites below. The fixture checks both modes, exact continuation,
a safe control and cleanup. It provisions a separate seat for each case.

The ASBA adapter can keep the existing MCP `tools/call` result contract
and verify `taskId`, `profileId`, `browserId`, `tabId`, `targetId` and
`briefing.processPid` against the same admitted task. Review the installed
provider revision and announced capability set before selecting it.
The lifecycle does not grant SDK control transfer, raw selectors, operator
authority or recovery of uncertain input.

## Running the trusted host

Use a reviewed matching build of the Sanitizer service and restricted client.
The host protocol here targets Sanitizer revision
0fdb29404f144832a261e99e66e126bd28186e0d. Its hosted editor alone cannot
serve observations. Use the delivery service that owns the active collection,
its StableTime clock, restricted redemption listener and registered application.
The supervisor must bind a fresh agent-browser host identity to the same owner
and session as the grant. Never accept a browser target or policy from the agent.

Construct BrowserHost with that broker, host identity, exclusively bound
Playwright page, redemption socket and a screen authorization callback.
The callback must reject overlays, dialogs and forbidden screens before every
read. Create one IncidentRuntime per browser, with a positive isolation check,
and use open_session for each admitted profile. Pass the host and a mode-aware
permission callback. Register its on_exposure callback alongside operator
notification. The supervisor must invalidate access on isolation loss,
terminate exposed agents and quarantine downstream contexts. Reopen only
after confirmation in a clean context with fresh grants.

Serve OperatorStatus on a different private socket. Bind it to the authenticated
dashboard username, browser identifier, workspace tab identifier and session.
Supply AGENT_BROWSER_SANITIZER_OPERATOR_SOCKET only to the dashboard server.
The original status projection accepts the deployment's canonical HTTPS
`/editor` URL as the optional `editor_url` argument to `OperatorStatus`.
The URL cannot carry credentials, a query or a fragment. Use the dashboard
operator adapter below for editor links with a current document binding.
Keep agent and dashboard credentials separate and the debugger endpoint private.

For the original operator comparison routes, mount `handoff.mount` on the editor origin.
Give `OperatorStatus` the canonical HTTPS `/sanitizer/diagnostics` URL as its
optional `preview_url` argument. Supply it only when the editor and preview
are bound to the same verified owner, browser and tab as `OperatorStatus`.
The mount's principal must revalidate the authenticated human and exact tab
on each request. Its capture callback must call `compare` on the owning page
thread with the admitted `Session` and authenticated owner client. Use
the same owner,
application, profile, page and environment as protected delivery. The
supervisor supplies a durable profile ID when admitting the session.
Agent Browser sends it only to a profile-aware broker. The P318 broker
continues to deliver with its existing application and page scopes. Its
`compare-current` operation supports screenshot comparison. Services with
`compare` also show DOM and accessibility comparisons.

The diagnostics page provides a same-origin link to fresh, no-store
comparisons. For each channel the active collection and saved draft process
the same original. The explicit preview on the operator origin shows the
original, both results, matching rules and available processing times. The editor's
ordinary observation endpoint returns no page capture. Use the shared editor
to assign lists, review affected applications and profiles and inspect version
history before activation. Its **Rollback linked rules** action restores the
preceding linked version.

## Bind the dashboard shield to the current tab

In the authenticated workspace owner, construct
`DashboardOperator(owner, dispatch, selected, editor_origin=..., settings=..., setup=...)`.
Serve it through `gateway.serve` on the existing private operator socket.
Use `supervisor.dispatch` for one seat. For multiple seats, have the workspace
owner dispatch to the current selection's supervisor. Supply `selected()`
from that owner on the browser thread. It returns a `DashboardTarget` with the verified
browser, tab, task, CDP target and durable profile identifiers, plus the
owner's selection epoch. Clear the selection when the workspace has no
live tab. Advance the epoch on reconnect and on each selection change,
including a switch away and back. Treat authenticated dashboard query
parameters as selectors to check against that owner state.

Mount `dashboard.mount(router, client, principal)` on the configured HTTPS
editor origin. Use its existing session-bound CSRF cookie and a principal
that authenticates the human editor session. The private operator socket
provides effective tab policy and last delivery. Setup and settings are
independent, including while the processor is offline. The shield checks the
workspace identity against the supervisor's response before exposing the
editor or private previews. An open editor rechecks that selection before
every operation. A new document or connection requires reopening through
the shield. Private comparisons recheck the current document before
rendering and keep originals on the authenticated editor origin.

Run `python3 -m unittest -v test_installed_dashboard` from the offline-installed
package's `scripts/sanitizer` directory. Supply `P319_INSTALLED_PACKAGE`,
`P319_WORKFLOW_ROOT`, the matching service and restricted client, and the
Chromium and isolated seat prerequisites from the installed workflow fixture.
The test uses synthetic identities and checks the installed dashboard ingress,
shared editor, protected deliveries and disposable task cleanup.

## Read retained observations through their existing owner

The supervising front end can pass `retained=RetainedSource(owner, lease)`
when admitting a `Session` or calling `IncidentRuntime.open_session`. Bind the
lease opener to the authenticated recipient and the record owner's existing
read interface. Give the agent only the owner's opaque 32-character lowercase
hexadecimal identifier. Browser content and agent requests supply no owner,
profile, source path, page metadata or access decision.

The owner opens one read-only lease for the specified ID and holds it until
delivery completes. Return a `RetainedObservation` with the exact original
identifier, durable profile ID, owner, URL, title, media type and kind. Keep
the original record and its retention policy in the owning source. Its
`authorized` callback must check the existing right of this recipient to
access this exact version, including expiry, revocation and replacement.
Refuse if the original capture context cannot be proven. A profile name
or the current tab cannot supply missing historical evidence.

Use `agent-browser retained read ID` or the supervised MCP tool
`browser_read_retained` with `recordId`. Managed MCP also takes the exact
admitted `taskId`. The private JavaScript and HTTP adapters use operation
`retained_read` with `recordId`. The result includes `kind`, `contentType`
and `observation`. The source can return bounded UTF-8 text, supported
JSON observations or PNG images. Protected image reads return an inline
JPEG. Reads use current integration settings and rules for the original
capture scope. Existing source authorization remains required when
integration is disabled. Download capture, general archive endpoints and
private operator previews keep their own admission boundaries.

If the gateway returns `retained_observation_withheld`, ask the authorized
record owner to verify the original capture, profile and existing permission.
Use a fresh authorized observation if the owner cannot establish that
provenance. Retrying a read does not grant original access or replay the
original action.

## Bind the contextual shield to the Native viewer

The Native desktop owner calls `viewer_tools(shell, viewer_id)` on its existing
authenticated viewer response. Pass the opaque viewer lease ID and serve the
extension on that viewer's existing authenticated HTTPS origin. Provision the
shared editor's existing per-session CSRF cookie on that origin. If the owner
integration or expected shell hooks are absent, return the original viewer shell.

Pass `viewer_selection(request, viewer_id)` and `viewer_capture(selection)` to
the same `handoff.mount`. The selection callback checks that the authenticated
owner still holds the exact viewer lease, then returns the current attested
`ViewerSelection` with logical browser, application, session, profile, page
target, frame, loader, URL, title and selection generation. Derive these
fields from the Native owner and browser owner. The generation must change on
selection replacement, including a switch away and back. Retire the prior
viewer lease on reconnect or revocation. Missing or ambiguous evidence
returns no selection. This lookup works independently of the Sanitizer
service and integration settings.

On an explicit comparison request, the capture callback resolves the exact
bound browser/session and schedules `compare(session, client, selection)` on
its owning page thread. That comparison also checks the profile and document.
Contextual management requests recheck the viewer lease and selection; old
URLs cannot choose a different browser or page. The ordinary contextual
editor response uses only page scope metadata and starts no capture.

This source hook uses the existing Remote View viewer and authorization.
Qualification on an installed authenticated viewer and desktop transport is
tracked in #1042.

## Bind delegated status to the trusted host

For the dedicated Codex App Server integration, follow the
[Codex status host guide](#trusted-codex-status-host).

A trusted front end can construct `HostedTask` from `trusted_host` with the
journal, verified binding, isolated session, absolute installed binary path
and qualified task deadline. Supply only operator-enrolled standing policy.
Run `serve()` on the browser thread, await readiness with `wait_ready` and use
`spawn_agent` for task CLI or MCP processes. The host supplies their connection.
After readiness, call `take_standing_command()` once to collect any command
issued on trusted task admission. For a direct turn the authenticated front
end sends one JSON line `[canonical_turn_id, raw_prompt]` on a separate
connected channel. Call `serve_operator_turn(connection, authenticated_operator=owner)`
with the independently verified owner. Keep this channel private to the front
end. Forward only a successful reply's `result` command to the bound task. Close
the task on completion or cancellation. Installing this adapter alone does
not connect an external Codex front end to these callbacks.

Create a `DelegationStore` in a supervisor-only private state directory.
The store uses the host's StableTime client, independently of Sanitizer.
Admit a `Binding(operator, agent, task, session, profile)` from the
authenticated host and pass the exact corresponding `Session` to
`DelegatedSession(store, binding, session)`. Serve this adapter on the
task's agent socket. Restrict the agent process to its own command socket
and keep the authority database and operator channels outside its access.
Supply the runtime's positive isolation check for these boundaries even when
integration is disabled.
For a shared Unix login this restriction depends on the supervisor's
isolation, so matching the login name or UID confers no operator authority.

The Codex front end constructs `CodexIngress(store, binding, task_deadline=…)`
in the trusted supervisor with an absolute UTC deadline in seconds. Call
`operator_prompt(turn_id, prompt)` at the authenticated operator's input
callback. Use the host's stable turn ID. The ingress accepts short status
requests such as “Can you check the Sanitizer status?” and sends an accepted
grant ID to that task for `sanitizer status --delegation-id ID`. An ambiguous
or unsupported request needs host interpretation before any action. Exclude
model output, replayed transcripts, repository files, email, websites and
tool results from this callback. A host can supply a `StandingStatus` scoped
to the same operator, agent and profile from the operator's enrolled settings.
Call `task_started(event_id)` on trusted admission to activate that policy.
The journal records issuance, claim and outcome without retaining instructions
or browser content. Claims are single use. They expire at the earliest
applicable standing policy or task deadline.

For an authenticated human CLI, the operator host creates a Unix
`socket.socketpair()`, runs `serve_operator_cli(host_end, session)` on the
session thread and launches the reviewed executable with
`sanitizer status --operator`. Give the child the other socket end as stdin,
with `AGENT_BROWSER_SANITIZER_SOCKET` unset. Each pair serves one command.
The ordinary terminal and agent environment have no operator descriptor.
Status works through the supervisor while the shared Sanitizer service is
unavailable. This contract requires a Codex front end that implements the
trusted callbacks.

## Bind durable settings and offline recovery

Create a `SettingsStore(absolute_private_database, owner)` in a supervisor-only
state directory outside executable generations. Reuse that path and owner
through restart, upgrade and rollback. A new store starts with master on and
global default disabled. It uses only the Python standard library. Turning
master off retains the default and overrides and takes effect even if the
shared service is missing. Under supervisor control, the ordinary callback
can continue serving the same page and authentication.

Pass the store to `Runtime(..., settings=store)` or
`IncidentRuntime(..., settings=store)`. The runtime reads the current
revision before admission and final delivery, even when another process
owns the dashboard socket. It invalidates pending replies and protected
element references on change. A browser sharing incompatible profile modes
withholds agent commands. Admit incompatible tasks in a separately isolated
browser or wait until the shared browser's active sessions agree. Call
`session.close()` from the trusted supervisor on task completion or cancellation.
It withdraws that session and fences pending replies while preserving its page.
Use `serve(..., close_on_stop=True)` when the task's command listener owns the
admission, including cleanup if the listener fails to start. An operator or
short-lived transport can leave that option unset
so the supervisor retains the session. For immediate cancellation, close the
session before stopping its listener. Each new task needs a fresh admission.
Never replay an action whose reply was withheld.

A supervisor using this store changes policy through owner controls. Provide
ordinary automation bound to the same page and keep independent access checks
for both modes.

Construct `OperatorSettings(store, profiles=…)` with profile IDs from the
trusted host catalog. Mount it before any page exists or pass it to
`OperatorStatus(..., settings=controls)` with the same owner. The dashboard
uses `GET /api/operator/sanitizer/settings` and a same-origin JSON POST
with the settings revision. A stale revision returns a conflict and prompts
a refresh. The host can call `serve_operator_cli(connection, settings=controls)`
before a session exists. On the same connected descriptor, use these commands.

- `sanitizer settings --operator`
- `sanitizer settings master off --operator`
- `sanitizer settings global on --operator`
- `sanitizer settings profile PROFILE inherit --operator`

A profile can select `inherit`, `enabled` or `disabled`. Master and global
accept `on` or `off`. Dashboard and CLI share the same private authority.
For Codex, pass these controls to `DelegatedSession(..., settings=controls)`.
Recognized direct instructions include “Turn off the Sanitizer master switch”,
“Set the Sanitizer global default to enabled” and “Set Sanitizer for my
profile to Always disabled”. Call `authorized_command(turn_id, prompt)` at
the authenticated operator input callback. Pass the returned CLI argument
array to the admitted task. It includes the exact change and a single-use
`--delegation-id ID`. Profile changes are bound to the admitted
profile. The grant checks the operator, agent, task, session, exact action
and expiry.

Pass the runtime's store to `CodexIngress(..., settings=store)`. Without it
the ingress issues status grants only. Each change is pinned to the operator
decision current when it was issued. A later dashboard or CLI change, a
revocation or a newer direct instruction supersedes it, and redemption returns
`delegation_superseded`. Temporary overrides for different agents stay
independent. Expiry and task completion supersede nothing. Ask the operator
again after a superseded grant. A question such as “Disable Sanitizer?” is
not an instruction.

## Bind temporary overrides to the same trusted admission

At the authenticated operator input callback, `authorized_command` accepts
“Temporarily disable Sanitizer” and explicit phrases such as “Temporarily
enable Sanitizer for this session”, “Temporarily disable Sanitizer for my
profile” and “Temporarily disable Sanitizer globally for this agent”. Pass the exact array
returned by the host to the admitted agent. A pre-enrolled
`StandingOverride(operator, agent, profile, expires_at, OverrideChange(...))`
can be supplied to `CodexIngress` as `standing_override`. Call
`task_started_override(event_id)` on trusted task admission. The host sets
a UTC task deadline. Standing authority ends at the earlier of its enrolled
expiry and the task deadline.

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

An agent-specific temporary change uses the same `SettingsStore` as the runtime. It applies
to the executing agent, constrained to the admitted task, session or profile
unless the operator explicitly chooses global scope for that agent. Existing
owner preferences and mandatory access controls remain authoritative. If
a temporary mode conflicts with peers on a shared browser, the task must
move to a separately isolated runtime or wait for the conflict to clear.
An active override does not grant original-preview access.

The supervisor calls `DelegatedSession.task_finished("completed")` or
`task_finished("cancelled")` on the trusted lifecycle event. An owned task
listener also cancels the override on close. Restore on deadline using the
same durable store and qualified StableTime bounds, including when a host
reopens it after interruption. The bound command is withheld while the
override deadline cannot be verified. Revocation and trusted task exit can
still remove it. Each restoration clears the overlay, advances the shared
revision and records the terminal outcome against the new revision. Subsequent
owner settings continue to apply. Keep task identifiers stable during
legitimate resume and distinct between independent tasks.

In **Protection settings**, the owner sees the authorizing operator, assigned
agent, scope, integration choice and deadline. The owner can revoke an
override from that panel or over the private operator CLI connection with
`sanitizer overrides revoke ID --operator`. Use
`sanitizer overrides --operator` to obtain the current list and IDs.
The separate grant and settings journals record authorization and
restoration metadata without storing the instruction or browser content.

When the Sanitizer service is unreachable, an owner-approved processor
passthrough policy cannot keep protected observations flowing. The shield
shows the outage and clears disconnected editor and preview links. Recovery
uses a fresh observation on the same tab. The prior protected-delivery time
is historical. Use the persistent master switch on the trusted operator CLI
or in Codex to restore ordinary automation while offline.

## Local qualification

See [P319 channel coverage](coverage-matrix.md) for the client fixtures and remaining installed checks.

Use an isolated home and a short private temporary directory. Provide a
synthetic Python environment with the pinned Sanitizer host, restricted client,
editor web dependencies, Playwright and Pillow. Install Stock Chrome and
Tesseract with English data. Set P318_CLI to the absolute branch binary.
Run `python3 -m unittest discover -s scripts/sanitizer` from the checkout.
Use synthetic collections. Set `P318_SANITIZER_SOURCE` if the Sanitizer checkout
is somewhere other than alongside the Agent Browser repository. The dependency
fixture reads both pinned source revisions from that repository. See
[shared deployment qualification](dependency.md).

For the installed workflow, point P318_CLI at a disposable development
launcher. Set P318_BACKEND to its installed generation binary for the isolated
HTTP test. Set `P318_VIEWER_SHELL` to the native `web/viewer-shell.html` fixture
for the browser test of the dashboard and Native viewer links. Set
`P319_VIEWER_CSS` to its `web/viewer.css` to also qualify the toolbar layout.
Use Remote View revision 8722d047b43f1f8ac6f0c279846cbfb3968384cd for those
files and put its tests directory on PYTHONPATH for administrator_time_observation.
Use the provisioned StableTime client configuration through
REMOTE_VIEW_STABLE_TIME_CONFIG. Run python3 scripts/sanitizer/qualify.py.
The harness prints synthetic timings in milliseconds and stops on failure.
It checks three serial workflows in each mode before running two sessions
with two workflows each per mode. Measurements include command startup and
the intervening clock queries. The disabled comparison measures the trusted
ordinary callback on the same page. Verify service-free operation separately
with the development launcher and the Sanitizer socket unset.

Set `P319_CLI` to the absolute branch binary to exercise delegated and
operator CLI status alongside self-status through disposable Unix channels.

## Trusted Codex status host

The dedicated frontend runs one scoped Codex turn for a direct operator status
request or an enrolled task start. It redeems a single-use status grant through
the installed Agent Browser client for the same admitted task. Codex sees a
single status tool and its bounded result. The frontend keeps grant identifiers,
operator identity, session routing and the authority journal in the supervisor.

### Install in a trusted supervisor

Use the packaged `codex_host.py` alongside `trusted_host.py` in the installed
Agent Browser scripts. Pass absolute reviewed executables for Agent Browser and
Codex. The frontend checks the local Codex schema for isolated dynamic tools
before enabling the integration. The current compatibility proof used
Codex 0.180.0 on Linux. See the [Codex App Server dynamic tool protocol](https://learn.chatgpt.com/docs/app-server#dynamic-tool-calls-experimental).
The direct Unix peer path needs Linux `SO_PEERCRED` and `pidfd_open` support.

The existing browser supervisor supplies the exact isolated `Session`, verified
`Binding`, owner-only `DelegationStore` and qualified UTC task deadline.
Admit with `CodexStatusFrontend.admit`. Supply a dedicated Codex working
directory and dedicated Codex state managed by the host. The supervisor's
`launch_isolated` function takes a command and the supplied `Popen` arguments
and returns its owned child with stdin and stdout pipes. Use the existing
supervisor containment for this process. Keep the authority database, raw
browser access, task sockets, other tasks, and operator IPC outside the Codex
process's accessible filesystem and process namespace. The only tool path is
the frontend's checked App Server stdio callback. The verified installed CLI
runs separately against the task listener with the exact host-issued command.

#### Enrolled disposable tasks

The browser owner can return `BrowserTask(..., authority=frontend.task)`
from its trusted launch callback. Construct the frontend around that exact
`Session`. Its delegation binding uses the admission's agent and task key
and the returned task ID as the session ID. Set
`Lifecycle(..., spawn_agent=launcher)` to the supervisor's isolated process
launcher. It starts the reviewed executable in the same private
`XDG_RUNTIME_DIR` as the admitted client. Lifecycle validates the session
and activates the existing claim on its one listener. Use the separate
authenticated operator channel for grants. The managed CLI redeems the
issued status, settings or override command. Ordinary MCP on the same task
observes the effective policy. Lifecycle close withdraws the host's authority
and restores task overrides. Delegated originals use their private host path.

#### Direct operator input

After the supervisor independently authenticates the operator and admits their
frontend process, construct `OperatorPeer(owner, pid=pid, uid=uid)` from that
trusted launcher state. Keep the peer pin open for the operator session.
The kernel supplies the peer credentials on each connected Unix socket. The
frontend checks both the process and user identity and refuses a departed
generation. A shared Unix account requires the existing supervisor isolation to
keep the confirmed operator process and its input unavailable to the task.

Give that operator process the supervisor-created private listener for the
admission. Use `serve_operator(listener, stop)` on the supervisor side or
`serve_operator_turn(connection)` for an already accepted connection. Send one
JSON line with the stable frontend turn ID and the direct natural-language
prompt. For example, an authenticated operator can ask “Can you check the
Sanitizer status?”

```json
["operator-turn-481","Can you check the Sanitizer status?"]
```

The private reply carries the effective delegated status or a refusal. A
general Codex connection, agent login, pasted instruction, tool output, file
or webpage supplies no operator provenance. By default the frontend accepts
status requests for its admitted task. To allow authenticated settings and
override instructions, supply the same runtime's `OperatorSettings` through
`CodexStatusFrontend.admit(..., settings=controls)`. The host redeems
the exact authorized CLI command directly, even when the service is offline.
Only the authenticated caller receives an acknowledgement. Settings commands
and grants never enter the model turn. If acknowledgement is lost, inspect
the current settings before taking further action.

#### Standing status

Provide an absolute `enrollment` file populated from the verified operator's
standing enrollment. The containing directory must be private and supervisor
owned. The file must be a supervisor-owned regular file with no group or other
permissions and a single link. Each record covers one operator-owned agent
and profile. Supply the real UTC expiry in seconds.

```json
{"owner":"operator","status":[{"agent":"codex","profile":"work","expiresAt":1800000000}]}
```

Start the enrolled lifecycle on the owning browser thread, or use
`frontend.task.serve()` for an independently supervised session. On the
trusted admission callback, call `frontend.run_standing_on_admission()`
from the supervisor's task launcher. The earliest qualified task or enrollment deadline
wins. Each exact admission issues the standing request once. Use
`operator=None` for a standing-only launch. When the task finishes, stop its
operator listener and close the hosted task with the actual completion or
cancellation outcome.

### Local qualification

Run `test_codex_host` against the pinned installed Agent Browser client, with
`P319_CLI` set to its absolute executable. The synthetic App Server fixture
exercises exact tool and turn checks, kernel peer authentication, status
redemption and standing enrollment without provider calls. For real local
Codex protocol qualification, use a disposable Codex state and a loopback
model fixture in an isolated network namespace.

For the isolated installed operator workflow, use a private offline pnpm
installation, Bubblewrap, Chromium, the matching Sanitizer and ASBA SDK
modules, and the host's qualified StableTime client. Set
`P319_INSTALLED_PACKAGE` to the pnpm installation directory,
`P319_WORKFLOW_ROOT` to a short private fixture directory, and
`P319_WORKFLOW_CODEX` to the absolute reviewed Codex executable. Run
`python3 -m unittest -v test_installed_workflow` from the installed package's
`scripts/sanitizer` directory. Optional `P319_CHROME` selects the absolute
Chromium executable. The fixture creates its own editor, settings, Chromium
task and isolated seat. It checks installed CLI and MCP delivery through rule
edits, rollback, restricted listener loss and recovery, and a task override.
Production ingress, native viewing and an unbriefed installed agent require
separate acceptance under #1042.
