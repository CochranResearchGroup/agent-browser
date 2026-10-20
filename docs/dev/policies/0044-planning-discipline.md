# Policy | Planning Discipline

## Policy

- Start substantive engineering work from a ticket under
  `work-item-traceability`. Keep outcome and acceptance there; link a bounded
  execution plan when complexity or continuity requires it. One artifact may
  serve both roles. Deliver the smallest useful vertical slice before widening
  scope. Supporting tooling and documentation must advance a named criterion
  or remove an evidenced blocker.

- Maintain one compact working state with unresolved decisions, current
  evidence locators, and the next bounded action. Update changes at material
  boundaries. Reuse settled decisions and unchanged evidence; reopen them only
  for new evidence, changed scope, or an applicable freshness trigger. Keep
  detailed history in canonical artifacts and read the needed excerpt.

- Give each investigation a discovery-call and returned-byte budget proportional
  to its question. Start with one focused graph query and one relevant source
  lookup, expanding for named unresolved questions. Prefer relevant diffs,
  functions, and failure excerpts; checkpoint when further reading stops changing
  the decision. Keep required evidence and source-change reread triggers intact.

- Adopt bounded planning discipline in every repo, with ceremony proportional
  to the work. Trivial one-step tasks do not need a plan artifact; substantive,
  multi-file, multi-step, risky, or resumable work does.
- Use bounded plan artifacts under `docs/dev/plans/` or an equivalent plans directory, not ad hoc note files scattered through the repo.
- Plan filenames should use a deterministic serial-plus-date prefix such as `0001-YYYY-MM-DD-plan-slug.md`.
- If the repo uses a canonical long-range plan such as `ROADMAP.md`, treat it as the source of truth for priority.
- When `RUNBOOK.md` is present, maintain sole current execution status with
  dated checkpoint headings and linked history under policy 0043.
- Treat planning migration for active repos as two phases:
  - structural migration to establish canonical files, naming, and wiring
  - semantic reconciliation to align plan text and lane status with the actual shipped state
- Configure deterministic planning audits to the repo's documented authority
  paths. Do not assume `docs/dev/plans`, `ROADMAP.md`, or `RUNBOOK.md` when the
  repo has an explicit equivalent such as `doc/dev/plans`.
- Each plan should carry an explicit deterministic state from a small fixed vocabulary, for example:
  - `PLANNED`
  - `OPEN`
  - `CLOSED`
  - `CANCELLED`
- Multi-track repositories may also use `BLOCKED`. Keep this outcome state separate from Git custody such as active worktree, paused ref, integration-ready, integrated, archived, or discard-approved.
- Keep authoritative plan metadata in a bounded header before the first
  second-level section. Auditors must not infer state or lane metadata from
  narrative body text, and should exclude recognized plan indexes such as
  `README.md` and `INDEX.md` from plan-file validation.
- For any plan in an active state such as `OPEN`, require a short `Current State` section that says what already exists and what still remains.
- Use bounded plan artifacts with explicit scope, non-goals, acceptance criteria, and definition of done.
- A plan organizes execution; it does not grant, consume, or renew authority.
  Once the user approves a goal, routine in-scope plan revisions, packets, and
  successors proceed under that standing authority. Do not ask for approval
  merely because the next step was not enumerated in advance.
- Keep plan altitude proportional to its horizon. A campaign or `/goal` plan may
  remain high-level when it preserves the objective, milestones, dependencies,
  gates, and outcome evidence; derive detailed implementation packets just in
  time instead of pretending every future step is knowable up front.
- Separate the stable objective and milestone plan from mutable execution state.
  Record material replanning as an explicit revision or successor plan rather
  than silently rewriting the goal to fit current progress.
- Keep goal-level control state outside any one plan version. Successor plans,
  packet retries, and reviewer replacement inherit standing authority, accepted
  finding ledgers, review-discovery counts, and no-progress history; they do not
  reset those controls merely by changing a filename or version number.
- When one reasonable next step is clearly implied and low risk, choose it and
  keep moving. Ask the user to choose only when alternatives would materially
  change the outcome, scope, cost, or safety envelope.
- Give each active execution packet one bounded outcome, owner, expected write
  surface, required inputs, validation evidence, and terminal condition.
- For measurement or optimization work, obtain and durably record the smallest
  usable baseline before expanding into broad matrices, soak, maintenance, or
  secondary acceptance checks. Order the packet so an early stop can still
  answer the primary measurement question; breadth may follow after that
  minimum evidence exists.
- Do not make independent acceptance axes one all-or-nothing packet by default.
  State which checks govern measurement validity, correctness, resources,
  maintenance, and evidence integrity, and how each result affects the others.
- When active work lives off the default branch, keep execution detail in the branch-local plan and publish only a compact active-lane projection to the default branch. Plan closure does not by itself authorize branch deletion or worktree removal.
- When a task is large enough to plan, explicitly separate:
  - parallelizable low-conflict tracks
  - critical-path serialized work
- Keep one critical-path owner visible even when subagents or parallel workers are used.
- Do not let one plan artifact accumulate endless follow-on polish; close it or open a new bounded slice.
- Reconcile plan state promptly when implementation lands, a successor
  supersedes the plan, or a gate blocks integration. Stale `OPEN` labels are
  continuity debt even when the implementation itself is sound; repair the
  record, but do not treat the label alone as a new approval gate.
- Do not equate plan activity with progress. Require current evidence that a
  slice advances an acceptance criterion or removes a verified blocker.
- Classify plan-only refinement, reviewer novelty, extra documentation, and
  speculative hardening as hardening rather than outcome progress unless they
  demonstrably remove a verified blocker or advance an acceptance criterion.
- If the repo adopts roadmap/runbook governance, keep plan wiring and plan state aligned with those canonical files.
- When the planning contract changes in a way that affects validation, update the deterministic audit helper in the same slice.
- Separate steady-state enforcement from legacy migration. A current/active
  audit may ignore closed or unclassified historical artifacts only when the
  report names what it excluded and the repo retains a bounded migration or
  baseline decision for that debt.
- An active-only audit may accept exact repo-local findings from
  `docs/dev/planning-audit-baseline.json` when the file records a rationale,
  review condition, and exact finding strings. Keep accepted and unused
  baseline entries visible in the report; do not apply the baseline to full or
  forced audits, and do not let one accepted finding suppress a new one.
- Absence of a plans directory is not itself an active-scope defect. Continue
  to require the configured directory during full or forced structural audits.

## Consolidation Planning

- Before sustained implementation, group known blockers and feature changes by
  shared dependency and intended user outcome. Define one coherent delivery
  batch in the existing plan: included work, unresolved questions, acceptance
  evidence, delivery boundary and explicitly deferred work. Preserve the full
  objective when an independently useful batch covers only part of it.
- Reconcile the batch when a second related defect appears or another expensive
  build, deployment or acceptance cycle is proposed. Decide whether to combine
  related fixes, split an independently useful outcome or defer unrelated work.
  Do not turn each newly discovered symptom into a standalone project.
- Make this a brief primary decision in the existing plan/checkpoint, not a new
  document, broad review or approval gate. Bound unknowns with a discriminating
  check; consolidation does not require discovering every possible defect.
- Record the critical path, independent worker assignments and least expensive
  capable routes under policies 0021/0045. Include inputs, exact write scope,
  evidence and stop conditions. A role name alone is not executed delegation.
- Use policy 0010's single evidence table, policy 0042's candidate freeze and
  selective revalidation, and policy 0028's complete delivery budget.
- Urgent operational mitigation may precede consolidation when delay would
  worsen the incident. Record bounded scope and deferred work afterward;
  mitigation does not establish full acceptance or renew cumulative bounds.
- New or materially revised substantive plans declare `Consolidation: required`
  and include nonempty `Consolidated batch`, `Delivery sequence and budget`,
  `Worker assignments`, and `Evidence and exit` sections. The planning auditor
  checks this structure; semantic completeness remains the primary's duty.
  Unmarked legacy plans are reported as excluded from this added check and
  need no bulk migration before ordinary work.

## Adoption Notes

Use this module as a baseline in every starter profile. A lightweight repo may
use short bounded plans only for substantive work; baseline adoption does not
imply that every turn needs a plan.

Use `roadmap-runbook-governance` as the stricter companion module when the repo keeps canonical `ROADMAP.md` and `RUNBOOK.md` authority.

Use `goal-execution-governance` when the plan will drive autonomous work across
multiple slices, sessions, context windows, or gates.
