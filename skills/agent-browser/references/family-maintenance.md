# Run passive family maintenance

Review all selected capability bindings in one report. The maintenance helper
projects saved targets and observations using [family readiness](family-readiness.md).
It detects recorded failures, unverified assertions, expired evidence, revision
or dependency drift, and changes since the previous coverage report. An
uncertain outcome points to reconciliation of the original operation.

## Produce the report

Run from the Agent Browser skill directory. Keep the input and any retained
report in the respective user's or tenant's private state directory.

```sh
node scripts/family-maintenance.mjs report < /absolute/private/maintenance-input.json
```

- `readiness` is the version 1 readiness packet, including an optional
  `previous` coverage report. Use finite StableTime bounds for installed
  evidence and synthetic timestamps for fixtures.
- `checks` contains one record per exact target scope. Each record carries
  `id`, `owner`, `kind`, `scope`, `demand`, `interventions`, `cost` and
  `benefit`. Use opaque, redaction-safe check IDs and public-safe owner role
  codes. Both use lower-case ASCII identifiers with hyphens and digits. Keep
  the mapping from a check ID to the full scope and underlying receipts in
  private configuration. Copy the full readiness binding into `scope`,
  including the current revision and dependency revisions. A retired target
  removed from the current input can use its last binding from `previous`.
- Use `kind: "passive"` for a saved readiness check. Paid, persistent,
  external, sensitive and reversible proposals receive a refusal from this
  helper. A passive grant applies only to local inspection of the selected
  binding and its saved evidence.
- Local reports require `authorization: { kind: "passive", ref, bindings }`
  for each checked binding. Supply an existing operator authority reference and
  exact bindings covered by it. The helper checks the submitted shape and scope.
  The caller verifies that the source authority is current, applicable, and
  belongs to the active user or tenant. Installed observations retain their
  own authority references under the readiness contract.
- Optional `schedule` selects the check IDs for this evaluation. Pass the
  stored record's `schedule` field. An absent schedule runs the explicitly
  requested checks once. A disabled schedule selects none.

The report distinguishes synthetic input from local input and reports the kind
of evidence when readiness used a receipt. Each check shows its state, reason,
applicable duration and limitation count, and previous coverage changes.
Resolve a check ID against the private packet when an authorized operator needs
the exact scope, evidence reference or limitation codes. Raw scope values,
evidence references, limitation text and authority identifiers stay out of the
report.

The backlog groups by responsible owner role and failure kind. Estimate demand,
human intervention, repair cost and expected benefit on the same 0–5 scale,
from none to highest. Failure counts come from recorded unsuccessful outcomes
and incomplete assertions matching the current binding. The group score sums
demand, intervention, benefit and recorded failures capped at five per check,
then subtracts estimated repair cost. The report retains the uncapped failure
count and gives each group a suggested next action. External dispatch requires
its own authorization and has no execution path here.

## Configure or restore a schedule

Open **Maintenance** in Automation Families. Import the **Maintenance packet**
used as input to the report command. Match its scope to the loaded catalog.
Inspect the owner, failure group and evidence for each affected check.

Save the JSON from `schedule-read` privately and import it as **Current schedule readback**.
Edit the schedule and download `family-schedule-update.json`. To restore a
previous schedule, also import **Earlier schedule readback** from the same
private directory and download `family-schedule-restore.json`. Check the
directory yourself because readbacks contain no directory identifier.

Pass the chosen file to `schedule-write` on standard input in that directory.
Read again and reload the current file to confirm the new revision. The
dashboard shows the imported revision until you reload it. Downloading a
file leaves the schedule unchanged. No check runs during this workflow.

Use an existing owner-controlled directory with mode `0700` outside the
repository. Keep one directory per user or tenant. The commands create owner-only
configuration revisions and return matching readback. There is no running
scheduler. The interval describes the intended cadence for a future scheduler.

```sh
node scripts/family-maintenance.mjs schedule-read /absolute/private/family-maintenance
node scripts/family-maintenance.mjs schedule-write /absolute/private/family-maintenance < /absolute/private/schedule-update.json
```

An empty directory reads as revision `0` with a disabled daily schedule.
A write takes `{ expectedRevision, schedule: { enabled, intervalMinutes,
checkIds } }`. Use a positive integer interval up to 525600 minutes and at
least one selected check for an enabled schedule. Use the latest readback
revision as `expectedRevision`. On `schedule_revision_conflict`, read the
latest revision and review the intervening change. To restore a configuration,
submit its previous `schedule` with the current `expectedRevision`. Each
successful write adds a revision. Schedule settings confer no authority to
run a test or dispatch an item.

## Call from local tools

The Node adapter exports `evaluateMaintenance(input)`,
`readMaintenanceSchedule(directory)`, and
`writeMaintenanceSchedule(directory, update)`. The browser-safe core exports
`evaluateMaintenance(input, evaluateReadiness)` and
`validateMaintenanceSchedule(schedule)`; callers supply the family readiness
projection and use the local adapter for persisted settings. CLI input and
storage errors return a JSON code with exit status 2. An individual refusal
appears in a successful report alongside other selected checks.

Fixture output proves the report and configuration behavior. An installed
observation describes the workflow and authority under which it was collected.
The report itself reads recorded evidence and performs no browser, provider, or
network actions.
