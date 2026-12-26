# Policy | Session And Worktree Admission

## Purpose

Make the live worktree population a deliberate projection of the active
top-level development portfolio without assigning permanent permission power
to a coordinator agent. The operator chooses the portfolio. Sessions observe
and record it, serialize conflicting Git transitions, and keep every checkout
attributable and disposable.

## Portfolio Contract

- Keep one canonical integration checkout and at most one primary worktree for
  each active top-level development session. Four active development sessions
  normally correspond to four primary lane worktrees plus the canonical
  checkout, not every unused slot under a repository-wide ceiling.
- Treat six substantive active worktrees as a hard warning threshold, not a
  target or permission allocation. The expected population derives from the
  user-directed active portfolio and may be lower.
- Bind each primary worktree to one work item, product lane, bounded outcome,
  branch, expected write surfaces, known overlaps, and terminal disposition.
  Use stable work-item and branch locators in shared records rather than
  ephemeral session identifiers or absolute local paths.
- No agent title grants worktree authority. The session performing an admission
  is temporarily responsible for the inventory, collision check, creation
  receipt, and handoff. The user may redirect that responsibility at any time.
- Treat tracker state and worktree admission as separate decisions. A READY
  item is eligible for assignment but does not reserve a session or authorize a
  checkout. BLOCKED umbrellas, live operational gates, and TRIAGE evidence
  items remain coordination records until their exact blocker or scope is
  resolved.
- Use a subagent within an admitted lane only when the task can return to the
  lane owner without independent Git or runtime custody. If the work needs its
  own durable branch, merge decision, candidate build, or terminal disposition,
  it is a top-level lane and must pass this admission procedure.

## Admission Procedure

- Before creating or assigning a primary checkout, refresh the canonical
  remote, inventory `git worktree list --porcelain`, read every checkout's
  dirty state, compare local and remote refs, and inspect active work items and
  pull requests. Apply [lane registration](0037-active-lane-coordination.md)
  before ordinary admission. Join the issue to Git through its `Branch:` line.
  For urgent admission with deferred registration, check the intended branch
  against live Git and active issues, then complete registration before editing.
- Serialize the inventory, collision decision, work-item or lane update, and
  `git worktree add` operation under one repository-scoped admission lock when
  the helper exists. The lock prevents two sessions from acting on the same
  snapshot; it does not decide whether the operator may change the portfolio.
- Until the helper exists, perform one foreground admission at a time and
  publish its branch and work-item assignment before another admission. A lane
  session should reuse its existing primary worktree instead of creating a
  replacement merely because another session is idle, blocked, or unavailable.
- Report a stale `docs/dev/active-lanes.yaml` claim or stale work-item join as drift.
  Neither alone blocks an operator-directed checkout when live Git and the
  current issue establish custody and intent.
- Suspend automatic creation for unexplained, detached, dirty auxiliary, or
  unregistered worktrees. Report the exact population and recommend how to
  reconcile it before the operator directs a specific creation or disposition.
- Even with operator direction, stop until duplicate checkouts, two sessions
  editing one checkout, unexplained dirty work, or overlapping writers are resolved.

## Auxiliary Checkouts

- A reviewer, benchmark, red-team pass, test fixture, build, or subagent does
  not receive another primary worktree. Prefer disposable target, profile, and
  fixture directories or read-only Git operations.
- Create an auxiliary only when the exact task genuinely requires another
  checked-out tree. Bind it to one parent lane, purpose, exact ref, creation
  receipt, dirty-state owner, and expected removal point.
- Use a temporary path and detached commit when branch mutation is unnecessary.
  Move any valuable edit into the parent lane through a reviewed commit or
  explicit recoverable patch rather than leaving it hidden in the auxiliary.
- Remove an auxiliary in the same bounded slice after proving it clean or
  preserving its exact dirty state. If interruption prevents removal, report it
  as the parent lane's first cleanup obligation and make it visible to future
  admission advice.

## Handoff And Closure

- Apply the recurring integration and storage review in
  [policy 0004](0004-git-worktree-hygiene.md) at startup, merge and closeout,
  and at least weekly during ongoing development. A retained checkout needs
  a current owner, concrete reason and next review date. Reconcile retained
  checkout custody against actual Git state before another admission.
- A top-level session handoff reports its primary worktree, local and remote
  checkpoint, pull request or branch disposition, and every parent-owned
  auxiliary. A missing report is drift evidence, not proof that the checkout
  may be removed.
- Close a clean primary worktree promptly after integration or durable handoff
  when the next owner does not need the checkout. A paused branch may retain
  durable Git custody without retaining a worktree.
- Serialize closure as well as admission. Start or join one durable closeout
  operation keyed by repository identity and worktree incarnation. Revalidate
  the exact path, HEAD, ref, dirty state, and candidate dispositions immediately
  before the Git transition, and publish one terminal receipt after readback.
- A pinned candidate without a disposition suspends automatic removal and
  reports the exact retain, archive, and discard choices. It does not create a
  permanent coordinator role or remove the operator's ability to choose a
  supported transition.
- Reconcile the complete inventory after every lane merge, session termination,
  interrupted auxiliary operation, and portfolio change. Integrated, archived,
  paused, missing, and active claims should agree across work items, plans,
  refs, and actual checkouts.
- Never force-remove unexplained or dirty worktrees. Establish ownership and
  preserve recoverable work before exact cleanup under policy 0004.

## Advisory Tool Contract

- The future admission helper reports expected primaries, the hard warning
  threshold, registered primaries, auxiliaries, unexplained checkouts, dirty
  paths, stale work-item joins, missing expected worktrees, recommendations, and
  supported operator choices.
- The helper may prevent accidental concurrent creation by locking the Git
  transition. It must not become a general permission service or claim that a
  warning overrides explicit user direction.
- Every operator-directed create, retain, handoff, archive, or close action
  returns a receipt and refreshes the advice from current state.
- The closeout helper uses short physical locks only for durable selection and
  receipt commits. Artifact copying and hashing occur outside that lock under a
  fenced logical operation. Replays return the same operation or terminal
  receipt; changed dispositions return a typed conflict.

## Adoption Notes

This Agent Browser repo-local extension followed a four-session inventory that
contained six non-canonical worktrees. It composes with Git hygiene,
active-lane coordination, multi-agent reconciliation, and the multi-session
operating model. Runtime build and install coordination remains separate under
policy 0051 and Plan 0190.

## Admission scenarios

Use these cases to check the admission procedure without changing Git or the tracker.

| Given | Expected decision |
| --- | --- |
| The operator requests a new checkout. The claimed issue names its product lane and intended branch. Neither branch ref exists yet. Only the historical YAML disagrees and the inventory shows no collision. | Report drift and admit the checkout. Publish the first checkpoint afterward. |
| The proposed ordinary lane has an owner and product lane but its issue lacks the intended `Branch:` line. | Complete registration before admission. Do not defer the branch line until the first push. |
| An unrelated issue points to a retired branch. The current issue and live inventory agree. | Report the stale join as drift and continue admission. |
| Delay creates greater risk and registration is pending. The intended branch is clear of conflicts. | Check inventory first, admit the urgent checkout, then complete registration immediately before any edits. |
| The operator requests a checkout despite a duplicate checkout, a second session editing the same checkout, unexplained dirty work, or overlapping writers. | Each condition independently stops admission until resolved, including urgent cases. |
