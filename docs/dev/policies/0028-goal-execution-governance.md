# Policy | Goal Execution Governance

## Policy

- Treat user resource ceilings as cumulative hard limits covering reasoning,
  tools, workers, validation, documentation, and closeout. Before execution,
  reserve capacity for a minimal recoverable checkpoint and define an earlier
  implementation stop threshold. Check the available meter before each bounded
  work unit and after expensive operations; start a unit only when its bounded
  cost plus the closeout reserve fits. When usage is unavailable or delayed,
  use a conservative observable work/time bound and report the uncertainty.
- At the implementation stop threshold, save the smallest recoverable state
  and end execution within the user ceiling. Defer optional review, broader
  tests, publication, and extended handoff writing when they would consume
  the reserve. Resource exhaustion overrides automatic continuation; resuming
  or renaming a packet does not renew a user ceiling without user authority.

- Apply this policy when autonomous work is expected to span multiple bounded
  slices, context windows, sessions, or human/runtime gates.
- Minimize total work to the user’s outcome, including model calls, tests,
  documentation, review, and replanning. Safety and explicit acceptance checks
  remain mandatory. Authorization permits an action; evidence of expected
  acceptance progress justifies spending effort on it.
- Preserve the user-approved objective as the stable goal contract. Do not
  silently narrow, expand, or rewrite it to match the work already completed.
- Treat that approved goal as standing authority for ordinary in-envelope
  implementation, validation, repair, retest, worker replacement, integration,
  and bounded successor packets. A packet hard stop ends that execution window;
  it does not revoke the approved goal or create a new approval gate by itself.
- Default to action, not permission seeking. When the next useful action is
  clearly implied by the objective, stays within the same target and mutation
  class, and is low risk, readily reversible, or already covered by explicit
  authorization and safeguards, take it without asking the user to approve the
  step or first manufacturing another packet. Record the decision afterward
  when it matters for continuity.
- Ask for new authorization only for a material departure: changing the
  objective, acceptance criteria, or non-goals; adding a new system, tenant, or
  private-data class; widening mutation scope; crossing into a destructive,
  external, legal, financial, publication, release, or public action not already
  clearly authorized; materially raising
  cost or resource ceilings; weakening a safety control; or choosing among
  materially different outcomes the user must decide. Preserve stricter gates
  only when they are explicitly established by higher-priority instructions,
  the user, or applicable repo/runtime policy and apply to the exact action
  contemplated. A broad label such as `runtime`, `provider`, `review`, or
  `live` is not an approval gate by itself.
- An approval stop must identify the exact proposed action, the applicable
  authority or safety boundary, and why no safe in-envelope default can make
  progress. Missing bookkeeping, a packet counter reaching zero, reviewer
  novelty, or generalized uncertainty is not sufficient by itself.
- Allow the campaign plan to stay high-level and derive bounded execution
  packets just in time under `planning-discipline`.
- Model execution as explicit states and transitions even when no graph
  framework is used. At minimum distinguish ready, active, awaiting-review,
  awaiting-gate, blocked, complete, failed, and cancelled states.
- Use `parallel-plan-design` to make dependencies, fan-out, joins, and retry
  edges inspectable. Every feedback cycle that can repeat model calls, tool
  calls, agent runs, mutations, or context growth must have one named
  controller, a semantic exit condition, and a hard bound.
- Treat material replanning as a new plan version or bounded successor packet.
  Preserve what changed and why instead of mutating execution history in place.
- At goal start and after a material change, establish one concise control
  record: current authority, unmet acceptance criteria, owned worktree scope,
  current evidence, ready and blocked work, checkpoint cadence, and exact
  applicable gates. Add delegation detail only when relevant. Do not recreate
  this inventory for every packet.
- Choose concrete bounds before starting: work-unit attempts, review/rework
  cycles, consecutive hardening/no-progress checkpoints, and maximum time,
  slices, or available runtime budget between durable checkpoints. If one
  metric is unavailable, another observable bound must still cover the loop.
  Repo-local defaults may supply these values; an individual packet need not
  restate them, and missing packet metadata does not block a first safe attempt.
  Bounds prevent runaway work; they are not consumable approval tokens.
  Reassess within the remaining goal-level allowance. Splitting, renaming,
  reframing, replacing a worker, or opening a successor does not reset effort,
  retry, or no-outcome-progress accounting for the same unmet criterion.
- Establish a finite overall time or cost ceiling in the existing goal control
  record before sustained execution. Include governance and all successor work;
  a local tactic change cannot increase that ceiling.
- Unless the approved plan sets a different finite allowance, reassess after
  two consecutive checkpoints without `outcome_progress` or 30 minutes of
  active work without it, whichever comes first. Include repair, validation,
  model waiting, review, documentation, and replanning in elapsed effort.
  `blocker_reduction` and `hardening` do not reset this allowance. Measure
  progress against a named acceptance milestone; trivial metric movement does
  not restart a stalled deliverable's allowance.
- At that bound, end the unsuccessful repair/retry approach. Continue a
  different ready approach autonomously only when current evidence explains
  how it will advance acceptance within the remaining overall budget. A new
  filename, fixed exception, passing suite, or larger context limit alone is
  insufficient. Preserve cumulative effort and report the changed tactic once
  in the current execution note. If no evidence-backed route remains, report
  the incomplete outcome and the specific missing information or decision;
  do not manufacture another governance task or request routine permission.
  Bounds prevent runaway work; they are not consumable approval tokens. When a
  local bound is reached, reassess, split the unit, change tactics, or continue
  a different safe ready unit only within the remaining cumulative milestone
  allowance. Escalate only when no meaningful safe action remains or an exact
  action-specific gate is reached.
- Before the first material action in a multi-packet proof, reconcile the
  remaining material allowance against every packet required for acceptance,
  including baseline and candidate comparison. If the allowance cannot cover
  the minimum complete proof, reframe before execution or record the scoped
  block; do not spend the last attempt on a packet that cannot satisfy the
  unchanged objective even if it passes.
- A failed sidecar, observer, maintenance check, or secondary verdict invalidates
  completed primary evidence only when the plan records a causal path from that
  failure to the evidence's identity, timing, correctness, or resource validity.
  Otherwise retain the primary evidence and report the secondary axis separately.
- Keep one primary orchestrator responsible for authority, the critical path,
  work-unit selection, integration, progress classification, and the final
  completion claim.
- Apply `subagent-workflow-optimization` when delegation offers a useful
  authorized lane. Apply `validation-and-handoff` for proportionate independent
  review and final outcome verification. Neither a worker nor a reviewer is an
  approval authority unless an explicit external contract says otherwise.
- At every durable checkpoint, compare the current state with the prior
  checkpoint and classify movement as:
  - `outcome_progress`: current evidence advances an acceptance criterion
  - `blocker_reduction`: a verified blocker or material risk was removed
  - `hardening`: resilience improved without changing acceptance state
  - `no_progress`: the goal state did not materially change
  - `regression`: evidence, safety, or alignment worsened
- Checkpoint at material state transitions, before context handoff, before a
  risky or gated mutation, at closeout, and at the configured cadence backstop.
  Routine low-risk steps inside one coherent unit do not each require a durable
  checkpoint or approval-like receipt. Record the state transition, current
  acceptance state, progress classification, evidence, material blockers, and
  next action or stop reason; add review or delegation detail only when those
  events occurred.
- A failed closed-world verification of an accepted blocking finding transitions
  the unit to split, reframe, block, or escalation; it does not silently reopen
  an unbounded review cycle.
- Allow at most one broad fresh-context drift-discovery pass per approved goal,
  and run it only when consequence, uncertainty, or observed drift makes
  independent discovery useful. After the primary adjudicates candidate
  findings, verification is closed-world against accepted findings plus
  critical regressions introduced by remediation. Plan versions and successor
  packets inherit the maximum rather than resetting it.
- Scope every drift guard to what its evidence actually affects. Stale evidence
  blocks the associated current claim; an unsafe dirty overlap blocks mutation
  of that overlap; an accepted blocking finding blocks the affected criterion
  or integration; and an exhausted loop bound blocks repeating that same loop.
  Continue unrelated safe work when it can still advance the approved goal.
- Continue automatically with a safe, authorized action when current evidence
  supports acceptance progress and the cumulative bounds permit it. Stop the
  affected approach when those conditions fail, even if more safe hardening
  or bookkeeping is possible. Continue independent work that can advance the
  goal; do not claim the whole goal is blocked merely because one route failed.
- An operator stop takes precedence over standing continuation authority.
  Preserve the incomplete result without further repairs or retries. Changing
  policy or recording a handoff does not resume a stopped experiment.
- Stop autonomous execution only when no meaningful safe in-envelope action
  remains, an exact applicable gate requires a user decision, or the objective
  is complete, cancelled, or disproven. Repeated hardening or no-progress first
  requires a local tactic change or bounded reframe; it does not automatically
  require operator approval.
- Set an evidence deadline for the first artifact that can answer the goal's
  primary question. When that deadline passes, simplify or split the packet
  before adding more instrumentation, documentation, review, or governance.
  Supporting work that does not improve the primary evidence by the configured
  checkpoint is overhead and must not silently become the new objective.
- Continue automatically whenever a useful in-scope action is available and no
  exact applicable gate blocks it. A recent checkpoint may support that choice,
  but creating another checkpoint is not a prerequisite for taking an obvious
  low-risk next step.
- Completion requires current evidence for every acceptance criterion. Token
  spend, elapsed time, test count, schema growth, documentation volume, and
  completed slice count are not completion evidence by themselves.

## Costly Replay

- Before a costly model/provider replay, name the acceptance milestone expected
  to move and the evidence that the repaired path can reach it. Prefer a local
  replay of the failing state plus the next transition when feasible. A passing
  regression proves the repair, not end-to-end readiness. Batch related known
  blockers before replay; do not spend a live attempt to discover a condition
  that can be checked locally. Keep this rationale in the existing checkpoint,
  not a new approval document. All successors inherit cumulative goal bounds.

## Delivery Efficiency For Bugs And Features

- Apply these rules to investigations, feature implementation, integration,
  and operational repair. Optimize for usable outcomes, not activity volume.
  The Plan0160 runs produced installed improvements but left the leading
  consumer acceptance unresolved after repeated ten-hour runs. Successful
  builds, fixture repairs and documentation did not justify that elapsed cost.
- Before sustained work, identify the smallest useful end-to-end outcome,
  its observable acceptance check, and external dependencies. Check early
  whether the original client, credentials, environment or operator evidence
  needed for acceptance is available. Request missing input then; continue
  independent work without pretending a synthetic substitute closes that gate.
- For debugging, state the observed failure and a discriminating next check.
  For features, implement one usable path through the intended integration
  boundary before broad polish. In both cases, distinguish product defects,
  fixture defects, environmental failures and unavailable inputs before editing.
- Use the existing control record, not another planning document. In addition
  to the overall ceiling, assess delivery economics at least once per 60 minutes
  of sustained work: what became usable, what remains on the critical path,
  cumulative elapsed time, and expensive builds/publications consumed. Report
  measured model cost when available; otherwise label token/time proxies.
  This assessment does not renew the allowance or override the earlier
  30-minute/two-checkpoint no-outcome threshold.
- Check the numeric overall ceiling at every material checkpoint. An absent
  ceiling is a planning defect to correct before sustained execution, not an
  unlimited allowance. If it has been exceeded, preserve the result and report
  the overrun; do not start a fresh investigation or build under a renamed unit.
  A user-specified time limit takes precedence over local defaults.
- At the no-outcome threshold, stop the failing tactic. Do not substitute
  more tests, a new fixture name, extra policy work, a smaller unrelated fix,
  or another model for the blocked deliverable. Continue only an independently
  useful in-scope outcome with evidence that it can advance within the remaining
  allowance; otherwise surface the exact missing input and incomplete result.
  Finishing a side task does not reset accounting for the original milestone.
- Consolidate known defects and feature changes into one qualified candidate.
  Apply policy 0044 before another expensive cycle or after a second related
  defect. Reconcile the known batch before selecting the next repair.
  Default to one full release build and one production replacement per completed
  implementation batch. A further build or replacement needs a demonstrated
  source defect or required acceptance gap, an explicit reason cheaper checks
  cannot resolve it, and remaining cumulative allowance. Record that decision
  in the current checkpoint; do not manufacture a new approval gate.
- Record only material execution changes in the runbook. Preserve detailed
  receipts by reference. A status refresh is not a new implementation milestone,
  and repeatedly refreshing a monitor paused for acceptance is not progress
  toward unattended operation. Follow policy 0043's 200-line compaction rule.
- Close out with separate statements of what is committed, what is installed
  or integrated, what a real user can now do, and what remains unverified.
  Report the time spent and whether the leading objective advanced. Neither
  a long run nor a long fix list earns a completion claim.

- Budget the complete delivery sequence before sustained execution: diagnosis,
  implementation, fixture qualification, integration, publication when needed,
  observation and closeout. Reserve time for remaining required stages before
  starting more implementation. Use ranges and name uncertainty. If the
  sequence cannot fit, disclose the shortfall or propose an independently useful
  split before spending it; retain the original goal and cumulative accounting.
- An additional-window proposal must say whether it can finish the user outcome
  or only an intermediate gate, and list what remains afterward. Parallelism
  may reduce elapsed time but does not erase cumulative worker effort.

## Adoption Notes

Use this module for repos that run `/goal`, unattended campaigns, multi-session
agent work, or other long-horizon autonomous execution.

Before calling adoption complete, adopting repos must define concrete checkpoint
and drift thresholds plus the required checkpoint-record fields in repo-local
policy. When a deterministic planning/runbook audit exists, extend it to verify
goal-plan versioning, checkpoint identifiers, progress classification, and the
configured bounds. Keep exact token counters, time windows, command names, and
runbook schemas repo-local.

The following defaults apply unless an approved plan supplies a different finite bound:

```text

## Local Goal Bounds
max_work_unit_attempts: 3
max_review_rework_cycles: 1
max_hardening_checkpoints: 2
checkpoint_interval: 30 minutes
max_checkpoints_without_outcome_progress: 2
max_active_minutes_without_outcome_progress: 30
overall_effort_ceiling: finite_value_required_in_goal_control_record
authorization_gate: material_departure_or_explicit_action_gate_only
continuation_default: execute_obvious_in_scope_low_risk
bound_exhaustion_mode: local_replan_before_escalation
max_review_discovery_passes: 1
review_verification_mode: closed_world_if_reviewed
checkpoint_mode: material_boundary_with_cadence_backstop
checkpoint_record_fields: state_transition, acceptance_state, progress_classification, evidence, material_blockers, next_action_or_stop_reason
```

The selector bundle's planning auditor supports `--goal-only` to verify this
contract without requiring roadmap/runbook governance.

Recommended companion modules:

- `planning-discipline`
- `parallel-plan-design`
- `subagent-workflow-optimization`
- `validation-and-handoff`
- `commit-and-push-cadence`
- `model-selection-and-calibration`
