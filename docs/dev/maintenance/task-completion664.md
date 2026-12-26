# Task operation completion after client loss

Product lane: PL-BUGFIX
Disposition: in-progress
Owning work item: CochranResearchGroup/agent-browser#664

An addressed page operation was committed as pending before dispatch, and only
the requesting MCP client recorded its result. A client that timed out or exited
left the original pending even after the browser owner finished the command.

## Repair

- The browser owner records the result before it replies. Both owner routes do
  this: the managed route that serves retained tasks, and the control-plane
  worker. Recording accepts only the exact sealed dispatch, context and action.
- The client's later completion reads the settled record and changes nothing.
- A client that loses its reply still records an unknown outcome. A later owner
  success replaces it for ordinary page actions. Native attempts keep their
  conservative budget accounting.
- When the owner also stopped, lookup returns `reconcile_original_outcome`.
  Explicit reconciliation then records an unknown outcome. It requires a finished
  service job, a worker that provably exited, or no job after the 300-second
  reply allowance. The managed route keeps no job. A command still running after
  that allowance can therefore be marked unknown, and a later success replaces it.
- No step dispatches the original again.

## Evidence

- `control_plane_records_the_outcome_when_the_caller_disconnects` fails with the
  owner recording removed (`pending`) and passes with it.
- `managed_owner_records_the_outcome_when_the_caller_disconnects` covers the
  managed route.
- `smoke:task-operation-recovery` passed with a disposable Chrome profile. It
  lost four successful replies and ended one MCP client during an evaluate. Each
  original settled as `owner_acknowledged`, and each page effect ran once.
- The same smoke failed on a build that recorded only in the worker. That build
  left the lost screenshot `uncertain`.

## Limits

The cause of the original slow replies is unknown. The two original operations
from the issue were not read, replayed or cleared. Installed acceptance on the
retained workflow, including preserving adoption, remains separate.
