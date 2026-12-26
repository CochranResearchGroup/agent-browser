# Policy | Active Lane Coordination

## Policy

- Use this contract in repositories where several projects, agents, branches, or worktrees may remain active at once. Keep lighter repositories on proportional planning and Git policy without requiring a separate lane ledger.
- Discover active development lanes from in-progress work items, live checkouts, local and remote refs, and open pull requests. Git proves checkout custody. GitHub Issues hold work-item intent.
- Treat `docs/dev/active-lanes.yaml` as a historical ledger. It is not admission authority and not the live discovery source. A stale or contradictory YAML claim is drift evidence.
- Give each development lane one stable work-item locator and one branch owner. Record objective, product lane, branch, owner, plan locator when one exists, dependencies, and overlaps on the work item.
- Give each substantive lane one accountable execution owner. When several lanes
  depend on shared schemas, roadmaps, catalogs, or other integration surfaces,
  name one coordination owner for those surfaces instead of allowing every lane
  to edit them independently. A person or session may fill more than one role
  when the portfolio is small and the ownership remains unambiguous.
- Keep source-lane ownership separate from shared-runtime effect custody. A
  work item may identify the lane allowed to request custody, but it does
  not acquire or prove a live lease. Covered production and staging mutations
  follow `0051-shared-runtime-effect-custody.md`.
- Keep plan outcome state separate from Git custody state. Use a small plan vocabulary such as `PLANNED`, `OPEN`, `BLOCKED`, `CLOSED`, and `CANCELLED`. Derive checkout custody from live Git rather than from a YAML custody field.
- Keep detailed plans with their topic branches. Expose deterministic metadata for lane, state, branch, target, integration method, dependencies, overlaps, and base or checkpoint evidence so an auditor can read it from an explicit ref without checkout.
- Do not put absolute worktree paths, ephemeral agent identifiers, secrets, tenant data, or private runtime details in shared work-item or plan records. Derive local worktree locations during reconciliation.
- Reconcile live worktrees, bounded local and remote refs, work-item branch lines, branch-local plan metadata, checkpoint SHAs, target ancestry, receipts, dependencies, and overlap before planning, handoff, integration, or cleanup decisions. Use exact branch selectors for bounded unregistered-lane discovery. Prefix discovery is an explicit broader survey and should not be the default in repositories with large historical branch namespaces.
- For active checkout custody, classify equal, local-ahead, remote-ahead, and diverged local/remote tips explicitly. Local-ahead, remote-ahead, and diverged state fail closed until the lane owner reconciles and publishes the intended checkpoint.
- Treat worktree presence as workstation-local evidence. When an in-progress
  work item names a branch that has no local checkout but its exact remote
  ref and checkpoint agree, classify it as healthy remote-active custody;
  require a local checkout only when evaluating local worktree claims.
- Fetching is a caller-controlled operation. A lane auditor must remain read-only and must not fetch, merge, rebase, push, delete refs, remove worktrees, edit plans, or infer authority from a clean report.
- Register normal work before admission by claiming the issue and recording its product lane and intended `Branch:` line. A new branch needs no existing ref or checkpoint. After admission, publish the first recoverable checkpoint at the earliest safe boundary and before another admission under policy 0052.
- Treat ordinary lane registration as necessary but not sufficient for local worktree
  admission. Assign at most one primary worktree to each active top-level
  development session through one serialized transition under policy 0052;
  unregistered and detached checkouts remain part of the required local
  inventory. No permanent coordinator agent is required.
- Do not silently resolve custody conflicts. Two lanes claiming one branch, missing custody, stale checkpoints, active local/remote mismatch, and unresolved overlaps fail closed until reconciled. A stale YAML ledger or a stale issue join is a drift report.
- Keep work-item intent current. Only when delay creates greater risk may an urgent lane defer registration until immediately after admission. Complete registration before editing. Urgency never bypasses inventory or collision checks.
- Reconcile worktree lifecycle with lane state. An integrated, archived, paused,
  or handed-off branch does not justify an indefinitely registered checkout;
  close an unneeded clean worktree after custody is verified and update the work
  item without erasing the branch's disposition.

## Adoption Notes

Adopt this module by default for multi-track product-engineering and operations-platform repositories. Add it to other profiles only when concurrent worktree, off-main planning, branch-registry, or multi-project signals justify the coordination cost.

Repositories may provide a deterministic auditor such as `audit_active_lanes.py`. Its report is evidence for reconciliation, not permission to merge, publish, discard, or clean up. A later generated projection may summarize Git and Issues; admission does not wait for that projection.
