# Track authentication journeys independently of provider requests

A provider can accept an identity while the application still lacks a session
or opens the wrong workspace. Begin with an access check and skip sign-in if
the requested access already exists. Retain independent evidence for identity,
application session, workspace and requested capability for each participant.

## Lifecycle

Keep a stable journey identifier, owner, participating requests and recovery
history across task, process and agent changes. Track the journey separately
from individual provider attempts so a handoff preserves pending work.

Expose the current state and next supported action. States cover inspecting
access, selecting a method, awaiting a provider response, awaiting human action,
verifying application access, reconciling an uncertain outcome, blocked,
completed and cancelled. Indicate explicitly when no action remains.
Use Wake for asynchronous notification and Remote View for human participation
where appropriate. Resume the original journey after intervention.

## Diagnostics and measurement

Distinguish integration unavailability, incomplete configuration, ambiguous
identity, origin mismatch, credential rejection, access denial, required user
presence, uncertain outcome and failed application verification. Report the
responsible component, safe observation, recovery options and outstanding
access checks. Required user presence can be a normal waiting state.

Measure completion rate, elapsed time, human interventions, unnecessary prompts,
abandoned journeys, integration failures and successful recoveries. Retain
only privacy-safe operational evidence. Keep secrets and private page content
out of diagnostics and metrics.
