# Record family qualification and drift

Use observed outcomes to assess readiness after [family development](developing-automation-families.md).
Retain the target definitions and append-only observation receipts in the
appropriate private user or tenant scope. Reference the existing owners of
identity, revision, authorization and task evidence. Include opaque IDs,
verified assertion IDs, duration and redacted limitation codes. Keep
credentials, account labels, task contents and artifacts in their owning stores.

From the Agent Browser skill directory, pass a JSON packet on standard input.

```sh
node scripts/family-readiness.mjs < /absolute/path/readiness-input.json
```

The helper exports `evaluateReadiness(packet)` for local consumers. The CLI
returns a coverage report on success or `status: "invalid_input"` and a reason
code with exit status 2. It does no network, clock, catalog or provider work.

## Bind the target and the receipt

The packet uses `schemaVersion: 1`, `evidenceScope`, `asOf`, `targets` and
`observations`. Use `synthetic` for fixtures and `local` for installed evidence.
For live evaluation and live observations, obtain finite UTC bounds from
StableTime's client or API. Pass `earliestUtc` and `latestUtc` in `asOf` and each
receipt's `observedAt`. UTC strings can carry up to nine fractional digits. Use
synthetic times for fixtures. The projection rejects receipts that could lie
after the evaluation and cannot order overlapping receipts for the same exact
revision and dependency set.

Each target and observation carries `applicationId`, `capabilityId`,
`identityId`, `methodId`, `profileRef`, `workspaceRef`, `revision` and
`dependencies`. Use `profileRef: null` when the method has no browser profile.
The bindings come from the authorities used for [discovery](family-discovery.md)
and workspace resolution. Treat two workspaces as different even when they
share an account or profile. Use the immutable procedure revision and a
nonempty map of owner-supplied dependency revisions. Include each relevant
application, browser or connector, guide and installation or identity binding
revision. Advance the applicable dependency generation after a relevant change.
Two receipts match only when all scope fields and revision values agree.

A target also carries the following fields.

- `baseline` and `baselineRef` describe its declared state and source. Baselines
  can be `discovered`, `documented`, `blocked` or `retired`. A declared blocker
  or retirement takes precedence over recorded outcomes until the owner changes
  the target declaration.
- `significant` marks additions or changes that need independent acceptance.
  `authorRef` identifies the candidate author.
- `assertionIds` lists the required observable checks. For example, confirm
  the exact design was found in the bound workspace and read back its status.
- `maxAgeMs` defines the approved risk-sensitive freshness window. Set a shorter
  window where stale evidence is more consequential.

An observation also carries the following fields.

- `ref` is the receipt's unique owner-issued locator. `evidenceKind` is
  `fixture` in a synthetic packet or `authorized_installed` in a local packet.
  Installed receipts require `authorityRef` for the applicable run. The helper
  checks scope and shape. The caller confirms source provenance and authority.
- `kind` is `ordinary` or `independent_acceptance`. For independent acceptance,
  include `candidateAuthorRef` and `discoveryRef`. The latter identifies the
  fresh agent's ordinary registry, skill and guide route. The agent independently
  verified the result without the author's conversation. Record its identity in
  `observerRef`. Acceptance requires the target's author and a different observer.
- `outcome` is `success`, `failure`, `blocked` or `uncertain`. Record
  `passedAssertions`, `durationMs`, `limitationCodes` and optional `recoveryRef`.
  Include only checks actually observed. A reported success with missing checks
  degrades readiness. An uncertain effect requires original-operation
  reconciliation under the owning workflow before any retry.

## Read and compare coverage

A new observed success gives meaningful additions `tested` readiness until
independent acceptance gives them `qualified` readiness. A verified success can
qualify a minor change. Fresh matching successes renew the window and preserve
any still-valid independent acceptance. Failure, missing checks, or expiry
produce `degraded`. Observed access blockers and uncertain outcomes produce
`blocked`. A failure or a freshness gap breaks the chain of acceptance. A new
success on a significant change then needs fresh independent acceptance.
When historical success exists for an older revision or dependency set, the
changed target reports `degraded` with a `historicalRef` until it has current
proof. Other scopes keep their own state.

Each `coverage` row carries the scope, `revision`, `dependencies`, `state`,
`reason` and `ref`. Rows supported by observations include the evidence kind,
observation time, observer, duration and limitation codes. `acceptanceRef`
identifies the independent receipt behind current qualification when applicable.
Consumers join on the complete scope before using a readiness claim. A fixture
report remains synthetic even when it exercises `qualified`.

Pass the previous same-scope report as optional `previous` to compare coverage
across runs. The `changes` array shows additions (`from: null`), removals
(`to: null`), and changed states, revisions, dependencies, reasons or evidence
references for the exact tuple. The report for the current run uses its own
observations. Keep the old report and receipts so degradations remain traceable.
Freshness decisions conservatively use the earliest possible observation time
and latest possible evaluation time. Qualification describes the observed
workflow and grants no authority to invoke a method or to repeat a prior effect.
