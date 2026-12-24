# Shared Sanitizer deployment

The Sanitizer owner controls deployment changes for every connected application.
Agent Browser's optional integration reuses a compatible deployment. Its ordinary
browser workflows can continue with integration disabled while the owner repairs
protected delivery.

The supervisor can use `SharedDependency` with an owner-controlled adapter to
diagnose and coordinate a deployment. This runs outside the agent's command socket.
Assign Agent Browser the protocols its qualified client actually supports.

| Operation | Operator action |
| --- | --- |
| `doctor()` | Check the current deployment and run a synthetic protected delivery for Agent Browser and all consumers in the owner's roster. |
| `ensure(revision)` | Pass a reviewed immutable revision. Reuse a compatible deployment, or stage and install the revision after the owner positively confirms absence. |
| `upgrade(expected_revision, revision)` | Coordinate with the existing consumers and select the current and proposed revisions explicitly. The owner verifies and stages the candidate independently before switching. |
| `rollback(expected_revision, revision)` | Select the current and retained revisions explicitly. The owner verifies the retained revision against the current consumer roster before restoring it. |

An incompatible deployment requires a revision that supports every consumer.
If a revision claims compatibility and a synthetic delivery fails, ask the owner
to repair that delivery and run the check again. An unreachable owner cannot
confirm absence. If the deployment or roster changes during verification, run
doctor and review the current state before trying another change. When activation
has an uncertain result, reconcile the active owner revision first. When an
active delivery check fails after activation, the owner can repair it or evaluate
the retained rollback against the updated roster. Each activation receipt requires
fresh active delivery checks.

The adapter supplies a versioned snapshot of the authoritative deployment and
complete consumer roster. A stopped, unhealthy, or unreachable deployment
requires diagnosis. Reserve an empty active deployment for positively verified
absence. Stage immutable releases away from active state and verify synthetic
delivery through each consumer's protected interface. Activation compares the
complete expected snapshot and switches atomically under owner custody. It
preserves collections and the previous release. Return a conflict on a snapshot
mismatch, and use `OwnerUnavailable` when an outcome cannot be established.

The isolated install, reuse, upgrade and rollback test archives Sanitizer
commits `0f065c125a3ece06e673d7cf2561143eeaa4f8a3` and
`0fdb29404f144832a261e99e66e126bd28186e0d`. Each probe loads the staged
broker and restricted client, redeems a real Unix socket observation for each
synthetic application identity and checks its application-specific replacement.
Active probes reopen the same synthetic owner state across the switch and
rollback. Other tests use stand-ins to inject incompatibility and roster changes.

Sanitizer's checked-in hosted systemd target serves the editor. Managing an
installed deployment requires a real owner adapter for delivery compatibility,
staging and atomic activation.

## Operator setup diagnostics

An authenticated operator can request setup diagnostics before selecting a tab
through `/api/operator/sanitizer/status?action=setup`. The dashboard sends only
`{"owner":"<verified operator>","action":"setup"}` to the private supervisor
socket. Serve `OperatorSetup` from `operator_status.py` there, or attach it to
an existing `OperatorStatus` for the same owner. Its `integration_enabled`
callback reads the supervisor's saved integration decision independently of the
shared service. Ordinary operation with integration off needs no supervisor
socket, Sanitizer packages, or OCR.

Configure `SetupDiagnostics` from `setup.py` with the owner adapter's `snapshot`
method, the exact `asba_application` identifier from the reviewed consumer
roster, and an `editor_for(deployment)` factory. The factory returns the
authenticated `sanitizer_editor.Client` for that exact revision and owner on
the private management socket. The owner must verify the deployment identity
and roster. Sanitizer's hosted editor unit serves HTTPS editor traffic through
ingress. The ASBA SDK's legacy `--sanitizer-settings` file selects rule data.
Neither source identifies the shared protected delivery service. The trusted
ASBA supervisor supplies the reviewed broker binding and application identity.

Diagnostics compare the owner's active protocol with Agent Browser and each
existing consumer. A matching deployment is reused as-is. If the owner confirms
absence, coordinate a reviewed installation with that owner. For an incompatible
revision, coordinate compatibility with every consumer before any switch. For an
unreachable owner or management listener, restore the private binding and check
again. An unconfigured binding needs the shared deployment and private client
from the ASBA supervisor. Diagnostics never stage, activate, or replace a release.

The authenticated `connections` response supplies application registration,
current application connectivity and the last successful protected delivery
timestamp independently. The timestamp is Unix seconds. That application-wide
metadata does not describe the effective policy of a selected tab. Continue to
use the separate session status endpoint for that selection. Compatibility here
means a protocol match and authenticated diagnostics, while installed protected
delivery is qualified through the actual consumer path.
