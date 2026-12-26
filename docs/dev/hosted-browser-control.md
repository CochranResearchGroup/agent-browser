# Hosted browser human control

Hosted viewing uses Native Remote View without changing automation ownership.
An application explicitly calls the public `browser_control` MCP tool to take
control of its task's browser. The existing task/profile/tab remain intact.

Call `browser_control` with `taskId` and `operation: "status"` to read the current
browser-scoped epoch and cooperative controller state. `view` has the same
non-mutating behavior. For `takeover`, supply the current `expectedEpoch`, an
attributable `actor`, a concrete `reason`, and optional `pauseReads: true`.
Takeover blocks new mutating commands across supported MCP, CLI and Service
routes. Default takeover still permits ordinary page observation; `pauseReads`
also blocks page reads and capture. Status and explicit return remain usable.

`return` or deliberate `override` requires the current epoch, actor and reason.
An eligible flight-clear human-held return keeps automation paused during its exact-target
URL observation, then commits agent ownership and the new epoch once. A failed
pre-commit observation leaves human ownership and the old epoch intact: inspect
status and issue a fresh explicit return intent, never replay an uncertain call.
Legacy journals, unresolved effects, existing awaiting-observation states and deliberate override
retain the prior awaiting-observation/reconciliation lane. Return never recovers,
reopens or silently replaces a lost browser. Override records attribution using
the caller's existing trusted runtime/operator admission; actor and reason are
descriptive attribution, not proof of authority. The adapter grants no additional
access and creates no viewer grant or permission. Applications must expose override
only through their existing authorized operator surface.

Each admitted mutating command records its request identity before dispatch.
An intervening takeover marks pending work uncertain. The effect may finish;
its later outcome is retained. No website effect is automatically replayed.
If a dispatcher exits with a pending request, return remains blocked until an
explicit `reconcile` request identifies that `requestId`, epoch, actor and reason,
and freshly observes the same retained target. Reconciliation refuses a still-live same-generation dispatcher or missing owner
identity. A terminal uncertain request also reconciles after control has already
returned, without manufacturing another human return. The exact owned standalone
task may use this operation; other standalone control mutations remain unsupported.
Before and after a fresh retained-target observation, original browser process
custody must match the live process. Stale epoch, changed task/target/process and
human ownership are refused. The original request and owner remain, with an
attributed observed_uncertain_no_replay outcome and unchanged epoch. No replay
or original-effect success is implied.

The CLI adapter uses the identical contract:

```sh
agent-browser --json mcp host-control TASK status
agent-browser --json mcp host-control TASK takeover 0 operator 'Assist with the current task'
agent-browser --json mcp host-control TASK return 1 operator 'Continue after assistance'
```

The MCP adapter supports `pauseReads`; its CLI adapter uses the default read policy.
State persists across app/daemon restarts without automatic timeout return.
Compact host snapshots/events include current controller ownership, epoch,
pending-outcome count, a bounded outcome sample and the latest attributable change.
The private durable journal retains full request outcomes and change history.

Status, view and task briefing project the same browser-wide pending count.
Each returned request carries `dispatchScope` for the requested task.
`{"kind":"other_target","proof":"terminal_checkbox_dispatch","tabId":"…","targetId":"…","processPid":123}`
requires matching producer completion and a terminal dispatcher flight for
an original CDP checkbox action on a distinct retained target of the same
live process and control epoch. The proof names the requested task's tab,
not the peer's tab. Other flights carry `{"kind":"browser"}`. The controller
owner, epoch, exact target and untruncated pending set must be rechecked before
a consumer relies on this projection. Browser dispatch scope carries no claim
about the website effect, account identity or credential admission. An active
task-operation receipt still binds reconciliation to its exact original task
after the dispatcher exits.

This is a cooperative control contract. Agent Browser coordinates its supported
routes and gives direct controllers current status. It cannot intercept arbitrary
OS input or unmanaged CDP clients. Such controllers must stop dispatch when human
ownership or awaiting-observation is reported. Account authentication, Native
viewer readiness and browser readiness remain independent observations.


The internal return-observation exception is purpose-bound and attested using a
private sidecar initialized during takeover. Public status/attribution fields alone
cannot construct it. Ordinary dispatch still enforces caller policy, exact retained
identity and current epoch; the attestation grants no effect authority or viewer
access. Missing or unusable provenance disables only the optimization and retains
the legacy return lane. The control JSON schema is unchanged. No user sign-in or
additional viewer-grant ceremony is introduced.


## Standalone human handoff return

Ordinary managed tasks support explicit `browser_control` return with current epoch, actor and reason. The adapter verifies the original process, retains human control during the same-target observation, then rechecks identity and commits the release once. Failed or non-live observations keep the hold. Takeover and override still require a hosted binding. Passive viewing is separate and never releases a human hold; original pending mode operations and uncertain effects remain explicit.
