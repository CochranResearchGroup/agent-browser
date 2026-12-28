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
commits `d517968f75b3a739593376fdf029b151f11dc24d` and
`944f46e869be5e654fff7e6c94ef633dce1a6e8b`. Each probe loads the archived
broker and restricted client and redeems real Unix socket observations for
both synthetic applications. It verifies application-specific rules, a
linked rule scoped to two profiles and the same marker on unlinked profiles.
Active probes reopen the same synthetic owner state across the switch and
rollback. Other tests inject protocol incompatibility and consumer changes.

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

## Coordinated upgrade and rollback

From the trusted operator host, use the packaged read-only offer command when
planning a change to Agent Browser, Sanitizer and ASBA SDK.

```sh
python3 scripts/sanitizer/upgrade.py \
  --owner "$owner" \
  --inventory "$owner_inventory" \
  --reviewed-releases "$reviewed_release_combinations"
```

Use the private owner inventory described in [operator host setup](host_setup.md#owner-inventory).
Supply a separate private JSON file in an owner-only directory, with mode 0600
and no symlinks. Its fields are `schema` (`agent-browser.sanitizer-upgrade.v1`),
`owner`, `asbaApplication`, `ownerGeneration`, `current`, `candidate` and
`qualified`. Record the owner generation whose consumer roster the review covers. Get the
current revisions from the respective owners' deployed artifact readbacks.

Each release combination in `current`, `candidate` and the `qualified` list
has this shape.

```json
{
  "agentBrowser": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "sanitizer": {
    "revision": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "protocol": 1
  },
  "asbaSdk": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
}
```

Use immutable source revisions or artifact digests bound to the reviewed
packages. A display version can refer to multiple executable builds or Python
wheels. Include only combinations with reviewed evidence of the SDK adapter's
Agent Browser compatibility, working protected delivery where configured, and
readability of the intended saved rules and settings. Qualify the current,
candidate and each intermediate combination, including the state that would
exist after rollback. Restrict the list to combinations of the retained and
proposed revisions. Use the Sanitizer owner's active protocol and exact
registered ASBA application for the current deployment.

An `offered` result includes the owner inventory generation, current
combination, ordered `upgrade` steps and reverse `rollback` steps. The
command checks the live owner inventory and every reported consumer's protocol
support before issuing an offer. An `incompatible`, `changed`, `unconfigured`
or `unavailable` result leaves the offer empty. Qualify an intermediate release
or recheck owner state before trying again.

The offer only reads the reviewed release file and owner inventory. It grants
no deployment authority. Each product owner selects and verifies its exact
revision one step at a time. The Sanitizer owner stages and verifies the
candidate and switches only under the current owner snapshot, using
`SharedDependency.upgrade` or `SharedDependency.rollback` with explicit
revisions. Recheck the inventory, retained revision, affected deliveries and
persistent settings before proceeding to the next step. If the owner reports
an uncertain activation, reconcile the active revision before issuing any
further deployment action.

Keep the Agent Browser preferences database and shared Sanitizer rule store in
persistent state outside executable release directories. Retain the previous
release until the planned rollback path can be exercised with that state.
A failed upgrade can leave Agent Browser protection blocked. Use
`agent-browser sanitizer settings master off --operator` through the trusted
offline operator CLI, or the authorized Codex control, to restore ordinary
Agent Browser automation while the owners validate the retained releases.
The master switch affects Agent Browser integration. Unrelated consumers keep
their shared Sanitizer service and rule policy. After validating recovery, use
the same operator control to restore the intended master setting and verify
fresh protected delivery.
