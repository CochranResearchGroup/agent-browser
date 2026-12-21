# Resolve and verify an application workspace

Start with a `matched` result from [family discovery](family-discovery.md).
From the installed skill directory, place that result in the `discovery`
property of a private JSON request and pass it through stdin.

```sh
node scripts/route-identity.mjs --settings "$private_settings" < "$private_request"
```

The optional `explicit` string selects an identity by its ID, label or a
confirmed alias for this application. Set `project` to the established project
ID when the task supplies one. The router uses the explicit choice first, then
the confirmed project binding, then the application's preferred identity.
When none applies, a sole discovered identity can be selected. An
`ambiguous_identity` result calls for clarification. Two workspaces under the
same email remain separate choices. Keep an `identity_unavailable` selection
and resolve its binding with the owner before proceeding.

## Keep confirmed preferences locally

Store the settings in a durable user-controlled directory outside the
repository and skill installation. Restrict access to the user. Use
`scope: "local"` with local discovery and `scope: "synthetic"` with fixtures.
Each application may supply aliases, project bindings and one preferred
identity. Omit collections or the preference when the user has yet to confirm
them. The router reads the file on each invocation. The catalog remains the
source of identity and browser profile references.

```json
{
  "schemaVersion": 1,
  "scope": "synthetic",
  "applications": [
    {
      "applicationId": "poster-studio",
      "aliases": [{ "name": "Studio team", "identityId": "team" }],
      "projects": [{ "projectId": "studio-brief", "identityId": "team" }],
      "preferredIdentityId": "team"
    }
  ]
}
```

An alias may refer to multiple identity IDs. Resolve the ambiguity with a
workspace-specific alias or stable ID. A project ID has at most one binding
per application. Keep private requests, settings and routing output in user
scope. They may contain identity, task and evidence references. Settings and
request errors return exit status 2 with a compact status. Routing decisions
return exit status 0 with their own `status`.

## Observe the selected workspace before effects

A `selected` result returns the requested identity and its existing profile
reference. Confirm current profile availability through its owner. In the
selected task, consult the application for the actual active account and
workspace. Resolve that combination to its workspace-specific identity
reference. A shared email, display name, selected browser profile or catalog
entry cannot establish that observation.

Repeat the routing request with the exact `taskRef` and an `observation`
object containing `evidenceScope`, `applicationId`, `taskRef`, `profileRef`,
`identityRef` and an owner-issued `evidenceRef`. `workspace_unverified`
requires a matching observation for that task, application and profile.
`workspace_mismatch` calls for reviewing the active identity while preserving
the intended selection. A `verified` local result permits continuation only
within the observed identity and subject to the task's existing permissions.

When a workspace switch is authorized, include a `correction` object with:

- `action: "switch_workspace"`, `authorized: true` and the exact
  `applicationId`, `taskRef` and `profileRef`.
- `observedEvidenceRef` identifying the original observation and the exact
  `fromIdentityRef` and `toIdentityRef`.
- The owner's `coordinationRef`, `peerImpact: "none"` and `switchScope: "task"`
  for an isolated switch. A shared switch uses `switchScope: "shared"` and
  requires `exclusiveAccess: true` backed by an active owner reservation.

The helper evaluates supplied coordination and authority evidence. Use the
application's existing procedure under that coordination after a local
`correction_allowed` decision. Hold the reservation across a shared switch and
observe the new workspace under the same task before proceeding. Resubmit the
original correction with the new observation and a new evidence reference.
`correction_refused` preserves peer work when impact or authority is uncertain.
Logout and reset require their own explicit approval and procedure.

The synthetic workflow exercises routing and the correction decision with
invented settings and observations. Its result reports `evidenceScope:
"synthetic"` and directs only fixture inspection or simulation. Actual profile
availability, owner coordination and post-switch workspace evidence require
authorized installed acceptance.
