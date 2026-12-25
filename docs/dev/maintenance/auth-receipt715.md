# Missing Browser receipt scope and recovery

Product lane: PL-BUGFIX
Disposition: accepted-evidence
Owning work item: CochranResearchGroup/auth-receipts#715
Related lane: PL-AUTH

A lost operation response can leave a browser-wide pending flight. A task on a
distinct retained target has usable dispatch-scope evidence when original and
current producer records prove a terminal peer checkbox dispatch. The Browser
status and briefing project that evidence for the current task. The flight and
original request remain available in their journals. For an unverified or
potentially shared effect, including a Native submission, the scope remains
browser-wide.

The original task can reconcile after conclusive dispatcher evidence and a fresh
same-target observation. The observation restores cooperative control evidence.
The operation readback still reports an unverified site outcome and denies
replay. A peer cannot reconcile an active task-operation receipt after its dispatcher
exits. Archive-only records do not supply positive dispatch scope.

## Qualification

- Development started on `dbbd7ca05fd651d707bc895b162c281060dd9d6e`.
  Source qualification used `a62a5c8b5aa02d52d96799bf836cdf9ff957ae4a`,
  composed on Agent Browser main `5617228a0d86d477c204936935ccdfc180f7938a`.
- Use the synthetic public MCP/CLI cases in `cli/src/mcp/host_control_tests.rs`.
  `receipt715_public` verifies independent same-browser recovery, peer receipt
  retention, Native restraint and original ownership recovery after exit.
- Both new Browser cases, all nine terminal-reconciliation regressions, and
  the two exact task briefing and task-operation readbacks passed. The broader
  public control module passed 11 of 15. Its four standalone return fixtures
  failed with `browser_control_epoch_changed`. The unchanged base sets epoch
  0, creates an invitation with `begin_handoff`, then requests return at
  epoch 1. The invitation preserves the epoch after Agent Browser #752.
  The unchanged standalone return preflight therefore rejects the fixture
  before transport. This attribution is verified from the base source.
  The focused tests ran with disposable state and a short private `TMPDIR`.
- The Auth receiver independently owns admission and verification of a receiving
  target, credential and website effect. Installed integration and authorized
  provider qualification remain open under the owning work item.

Workspace Rust formatting and strict Clippy passed. The task briefing client
and TypeScript check, Service Client suite, policy wiring, Remote View guidance
checks and docs production build passed locally.
The docs build reported the workspace's multiple-lockfile warning and generated
all 44 pages. The branch is for source review through the normal PR to main.
Shared main later advanced to `9176beac6758b1ee69ec999ec86121140335cb1a`.
Git's merge-tree check against the qualified source produced
`718b4fb8044046882c4c2428f8ac46a348f25921` without conflicts. Reconcile that
target before integration and rerun the affected Rust gates on a composed
candidate.
Publish the user-scope skill only from pushed main.

## Integrated Browser source qualification

The combined executable source is
`af193b66af27a0fbf2e8f4d915b21bfaa5ff5694` on main
`9176beac6758b1ee69ec999ec86121140335cb1a`. It includes the #715 local
receipt `48be2e38eca2204523495fb277b8ccbb80bd3377` and the #720 source
`0c939994aca707fef47bfc6c40c1e1e445e2dcbb` with its evidence tip
`a7001f553d5ff79dd2c2138bf6554210eae8b878`. The owning Rust source and
fixtures for both work items matched their independently qualified files.

- The exact base ran the four `mcp::host_control::tests::standalone_handoff`
  cases in isolation. All four failed with `browser_control_epoch_changed`.
- The combined `mcp::host_control::tests::` module passed all 11 scoped
  receipt and terminal-reconciliation cases. Its other four cases matched
  the base's failing names and error code exactly. The standalone return
  fixture failure therefore predates both integrated changes.
- All 12 `native::browser_host_reconnect::` cases passed, including the
  public #720 reconnect journey. Both exact briefing and original-operation
  readbacks passed. The total is 25 relevant Rust passes.
- Workspace formatting and strict Clippy, Task Briefing client and types,
  Service Client, policy wiring, handoff guidance, changed documentation
  links, and the 44-page docs build passed locally.

The scoped Rust checks used `scripts/ci/rust-tests.sh --focused` with a
short private temporary directory and synthetic fixtures. Rust quality used
`scripts/ci/cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check`
and `scripts/ci/cargo-safe.sh clippy --workspace --manifest-path Cargo.toml -- -D warnings`.
The documentation build emitted the multiple-lockfile warning and completed.

The normal source PR into main can carry this exact local validation and
the baseline failure comparison. Installed Browser/Auth interoperability,
real Native reconnect and authorized provider acceptance remain separate
qualification gates. Publish the user-scope skill only from pushed main.
