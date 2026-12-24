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
