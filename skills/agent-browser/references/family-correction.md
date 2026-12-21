# Correct a reusable family procedure

Use a family correction when an established read-only procedure has drifted
and the original outcome and verification checks still apply. A renamed
status field is a typical correction. Use the [family development
workflow](developing-automation-families.md) for broader changes and the
[teaching review workflow](teaching-review.md) for teaching candidates.

The family owner keeps one journal per exact application, capability,
identity, method, profile and workspace tuple. Create an empty owner-only
directory outside the checkout in approved user or tenant storage. On POSIX
use mode 0700 and a local filesystem with atomic hard links and directory
synchronization. Give the directory to the trusted owner and its authorized
readers through their existing access controls.

From the Agent Browser skill directory, send requests on standard input.

```sh
node scripts/family-correction.mjs /absolute/private/journal < /absolute/private/request.json
```

The script exports `runCorrection(directory, request)` for local consumers.
A refused CLI request returns `status: "refused"`, a reason code and exit
status 2. Keep request packets, journal records and output within the same
private boundary. Reference existing records using owner-issued IDs. Leave
credentials, raw observations and account contents with their owners.

## Capture the failure and stage the correction

1. Resolve the normal route through [family discovery](family-discovery.md).
   The owner initializes its journal once with `action: "initialize"`,
   `operationId`, `evidenceScope`, `target` and `procedure`. The target is
   the current [readiness target](family-readiness.md), including its
   immutable revision, approved freshness window and full dependency map.
   The procedure includes `guideRef`, `effect`, `sensitive`, `assertionIds`
   and its effective guidance. For a read-only locator, use
   `readLocator: {role, name}` for the established read operation. Roles
   eligible for automatic correction are status, heading, region, cell, row
   and textbox. Use a specific accessible name. The owner is responsible for
   using the locator only to read and verify the addressed result.
2. Send `action: "inspect"` to read the exact `binding` and `active` pointer.
   Save its `head` as `expectedHead`. Prepare a complete proposed
   `procedure` and send it with `action: "capture"`, a new `operationId`,
   `expectedHead`, `authorRef`, `asOf` and `sourceObservation`. The
   observation is the original failure, blocker or uncertainty in the
   readiness receipt format, bound to the current revision and dependencies.
   For an uncertain outcome also include the original owner's
   `originalOperationRef`. Keep the returned immutable `candidate.revision`
   for verification. Capture leaves the active pointer in place.
3. If the original outcome is uncertain, look up the original operation
   with its owner. An unobserved, pending or uncertain result keeps the gate
   closed. Once the owner establishes completion or absence of effect, send
   `action: "reconcile"`, a new `operationId`, `expectedHead`,
   candidate `revision`, `asOf` and the owner's `receipt`. Include
   `originalOperationRef`, receipt `ref`, `outcome` of `completed` or
   `no_effect`, `observedAt` and `evidenceKind`. An authorized installed
   receipt also requires `authorityRef`. Reconciliation gives no authority
   to repeat the original effect. Keep the original operation and its
   result or cleanup obligation with the owning workflow.

## Verify and adopt

Run the existing read-only verification for the immutable candidate under
applicable workflow authority. For a local journal, use finite bounds from
StableTime's client or API for capture, observation, reconciliation and
promotion. A fixture uses synthetic times. Retain the observed result,
duration, limitations and exact source IDs under the readiness contract.
Keep fixture evidence in a `synthetic` journal and authorized installed
evidence in a separate `local` journal. The caller obtains each owner-issued
receipt from its authoritative workflow, including applicable scope and
authorization. A JSON label alone cannot establish provenance.

Send `action: "promote"`, a new `operationId`, `expectedHead`, candidate
`revision`, the owner-read `currentDependencies`, `asOf` and the retained
verification `observations` for that revision. The helper evaluates these
receipts using the existing readiness contract. Verification must occur
strictly after capture and any required reconciliation. Qualification requires
all original assertions, the exact scope and dependencies, freshness and
independent acceptance where the target requires it. A changed assertion,
sensitive procedure, changed effect, or change beyond the existing read
locator returns `explicit_review_required`. Take the preserved candidate to
the appropriate owner for explicit review. Review and publication of broader
changes use the owner's existing workflow.

After discovery, an authorized consumer can read `inspect.active.procedure`
from the owner's journal for subsequent use. Compare the full binding to
the resolved route and current dependencies before using it. Qualification
records the observed result and can expire, so use current readiness and
ordinary workflow authority for each subsequent task. The pointer affects
consumers that use this journal. Catalog registration, SiteGuide publishing,
teaching approval, execution and provider actions remain with their
respective owners.

## Conflicts, lost replies and rollback

Save each operation ID and full intent before calling the helper. After a
lost reply, use `action: "lookup"` with that `operationId`. A matching
same-ID request returns the retained result without changing the current
pointer. Reusing an ID with changed intent returns `operation_conflict`.
Resolve `not_observed` against the original caller before another attempt.

The journal commits a complete new record to one exclusively claimed sequence
slot. Competing requests can receive `concurrent_write`, `revision_conflict`
or `candidate_parent_conflict`. Re-read the active pointer and retained
operations. A loser can capture a new candidate against the winning revision
and qualify it with fresh evidence. An interrupted write may leave a hidden
temporary file outside the committed journal sequence. A lookup reads only
committed records.

To restore the immediate predecessor of the active promotion, use
`action: "rollback"`, a new `operationId` and its exact `expectedHead`.
Rollback appends its decision and uses a new head even when the revision
returns to its previous value. Old candidates and receipts remain available
through their original operation IDs. Reassess readiness before reusing a
restored revision where the environment has changed.

The Poster Studio fixture captures the locator change from “State” to
“Design status,” observes the same design with status **archived**, and
recovers the predecessor through rollback. The provider-free tests exercise
scope, stale proof, review, reconciliation and competing revisions.
Real installed workflow, provider behavior and deployment require separate
authorized evidence.
