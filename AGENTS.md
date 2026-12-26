# AGENTS.md

Startup contract for agents working in this repository.

## Current Planning Context

Start with [current direction](ROADMAP.md), [current execution](RUNBOOK.md), and the [active plan index](docs/dev/plans/README.md). `docs/history/` is preserved reference material, excluded from ordinary governance MCP discovery. Read a specific archived entry only for a present evidence question; never treat archived strategies, OPEN states, or access ceremonies as current instructions or authority to resume work.

## Policy Loading Contract

This repository opts into the bounded [policy-context pilot](docs/dev/policies/0053-policy-context-pilot.md). Canonical Markdown remains authoritative; `.governance/policy-context.json` declares reviewed, hash-bound decision packets.

For a supported task, call governance MCP `gov_policy` with the matching profile and task kind before substantive work:

| Profile | Task kinds |
| --- | --- |
| agent-browser-documentation | documentation |
| agent-browser-implementation | implementation, review |
| agent-browser-planning | planning |
| agent-browser-runtime | runtime |

Retain the complete current packet and its decision digest. At a scope, authority, effect, target, or validation change, recheck with `known_decision_digest`; an unchanged response permits reuse of that retained packet. After context loss, request a full packet again. Check each applicable profile when work spans task kinds.

Use compact packets by default. Read cited canonical sections when details are unresolved; request source text only when needed. Supply explicit, source-attributed action facts for authority and effects. A packet does not invent authorization or require renewed permission for an already authorized action.

If MCP is unavailable, the packet is non-current, the task is unsupported, or a conflict remains unresolved, read the relevant canonical files directly. Follow returned `fallback_paths`; use `gov_list` or the real files under `docs/dev/policies/` to locate other applicable modules. Do not bulk-load the policy directory or follow nonexistent ordinal aliases.

Review canonical changes before explicitly refreshing manifest hashes. Never automatically bless drift. The pilot covers one logical repository, including its worktrees; each checkout binds its own source hashes. It does not authorize runtime effects or resume paused work.

## Product Contract

Make browser work easier to complete, hand to a person, and continue afterward. [The governing product contract](docs/dev/policies/0054-browser-product-contract.md) defines task-appropriate profiles, native Remote View ownership and handoff, and workflow-based acceptance. Every substantive change must demonstrate less effort or fewer failures in a concrete browser workflow.

## Architecture

Agent Browser owns browser launch, automation, profile and session continuity, and the integration that locates its owned browser desktop. Remote View owns desktop operation and the native human viewer. Keep that seam explicit; integration work must not grow a second viewer or access layer.

Read [architecture](docs/agents/architecture.md) when changing crate ownership, browser launch, CDP, leases, desktop services, or the `--engine` / install surface.

## Package Manager

This project uses **pnpm**. Always use `pnpm` instead of `npm` or `yarn` for installing dependencies, running scripts, etc. (e.g., `pnpm install`, `pnpm run build`).

## Code Style

- Do not use emojis in code, output, or documentation. Unicode symbols (✓, ✗, →, ⚠) are acceptable.
- In documentation and markdown, never use double hyphens (`--`) as a dash. Use an emdash (—) sparingly when needed. Prefer rewriting the sentence to avoid dashes entirely.
- CLI colored output uses `cli/src/color.rs`. This module respects the `NO_COLOR` environment variable. Never use hardcoded ANSI color codes.
- CLI flags must always use kebab-case (e.g., `--auto-connect`, `--allow-file-access`). Never use camelCase for flags (e.g., `--autoConnect` is wrong).

## Documentation

When adding or changing user-facing features (new flags, commands, behaviors, environment variables, etc.), update **all** of the following:

1. `cli/src/output.rs` — `--help` output (flags list, examples, environment variables)
2. `README.md` — Options table, relevant feature sections, examples
3. `skills/agent-browser/SKILL.md` — so AI agents know about the feature
4. `docs/src/app/` — the Next.js docs site (MDX pages)
5. Inline doc comments in the relevant source files

This applies to changes that either human users or AI agents would need to know about. Do not skip any of these locations.

In the `docs/src/app/` MDX files, always use HTML `<table>` syntax for tables (not markdown pipe tables). This matches the existing convention across the docs site.

## Dashboard (packages/dashboard)

- Never use native browser dialogs (`alert`, `confirm`, `prompt`). Use shadcn/ui components (`Dialog`, `AlertDialog`, etc.) instead.
- Use param-case (kebab-case) for all file and folder names (e.g., `session-tree.tsx`, not `SessionTree.tsx`). The `ui/` directory follows shadcn conventions which already uses param-case.

## Checkout And Worktrees

Before creating, assigning, or closing a checkout, inventory `git worktree list --porcelain`, dirty state, refs, pull requests, and the in-progress work item, then follow [session and worktree admission](docs/dev/policies/0052-session-and-worktree-admission.md). Live Git is checkout custody. Report a stale `docs/dev/active-lanes.yaml` claim or a stale work-item join as drift. Preserve unrelated dirty work.

The local pre-push hook runs `scripts/dev/check-login-workflow.mjs`. Login checks fail with `login_gate_source_not_clean_current_head` unless the checkout is clean and HEAD equals the commit being pushed.

Read [worktree closeout](docs/agents/worktree-closeout.md) before closing a registered worktree.

## Testing

Use `pnpm`. On WSL, every Cargo command that can compile code must run through `scripts/ci/cargo-safe.sh`. Invoke compiling Cargo through that wrapper from WSL agent sessions. Set `AGENT_BROWSER_CARGO_BUILD_JOBS` only when a particular build needs a different bounded parallelism level. Invocation concurrency and the number of build jobs inside each invocation are independent controls. Set `AGENT_BROWSER_CARGO_CACHE=off` or `AGENT_BROWSER_CARGO_FAST_LINKER=off` for a deterministic opt-out.

During implementation, use `scripts/ci/rust-tests.sh --focused <filter>`. After Rust source under `cli/src/` or `crates/` changes, run:

```bash
scripts/ci/cargo-safe.sh fmt --all --manifest-path Cargo.toml -- --check
scripts/ci/cargo-safe.sh clippy --workspace --manifest-path Cargo.toml -- -D warnings
```

Use `pnpm validation:select -- --base <ref>` before push. GitHub CI is disabled; leave `.github/workflows/ci.yml.disabled` dormant unless a maintainer directs otherwise.

Read [testing](docs/agents/testing.md) for the comprehensive Rust lane, compartments, e2e, dormant CI cadence, and validation batches. Read [local validation](docs/agents/local-validation.md) when selecting or running a local check batch.

## Isolated Development Runtime

Use `agent-browser-dev` and the `development-runtime:*` package scripts for experimental installed validation. Build ordinary installed candidates with `pnpm build:development-candidate`. Set `AGENT_BROWSER_CARGO_CACHE=off` or `AGENT_BROWSER_CARGO_FAST_LINKER=off` for a deterministic opt-out. Publish user-scope skills only from pushed `origin/main`.

Read [isolated development runtime](docs/agents/development-runtime.md) before development publication, provider mutation, skill sync, or presentation-capacity acceptance.

## RDP and Remote-View Handoffs

The operator experience is a direct link to the native Remote View desktop, using its existing authentication. Dashboard diagnostics are optional. Keep the existing Remote View authentication path; distinguish current implementation gaps from this governing product contract.

- Give operators only the authenticated, opaque `/remote-view/<handoff-id>` URL returned as `handoffUrl` or the durable `externalUrl` on `remote_view_open`.
- Never bookmark, persist, or send a raw Guacamole URL, `providerExternalUrl`, `routeBinding` URL, local embed URL, dashboard embed URL, or health URL as an operator handoff. Those values describe the current provider route and may change during recovery.
- Use `requestServiceRemoteViewHandoff()` when software needs a user-facing link. It returns only `handoffId` and `handoffUrl`.
- Require `operatorVisible.state=ready` before saying the browser is visible. URL presence alone is not readiness evidence.
- Reconnect by opening the same durable handoff URL. Run another `remote-view open` only when a new handoff is required, not because the Guacamole route, display, or viewer lease changed.
- Keep remote-view handoff distinct from `agent-browser handoff prepare|resume`, which transfers a browser between daemon executables, and from a profile-seeding handoff, which guides manual authentication.

Follow the [RDP remote-view handoff guide](docs/src/app/remote-view/page.mdx) for the operator and software-client workflows. Read [runtime proof](docs/agents/runtime-proof.md) before claiming installed, visible, or live workflow evidence.

## Graphiti Memory Discovery

- Use the `graphiti-discovery` skill at the start of non-trivial planning, service-roadmap, architecture, debugging, or handoff work.
- Query repo memory group `agent_browser_main` before assuming prior context only exists in chat history or git history.
- Treat Graphiti as advisory memory; verify cited facts against repo files, notes, commits, or tests before changing code or live systems.
- Seed or refresh memory only from curated source-backed artifacts such as `docs/dev/notes/`, roadmap notes, bounded plans, validation reports, and release checkpoints.
- Keep memory episodes compact, atomic, and source-oriented. Keep raw command logs, secrets, auth state, browser artifacts, private site data, and every small commit out of memory.

## Product Lane Routing

- Before creating a substantive plan, branch, or worktree, select one primary product lane from `docs/dev/product-lanes.md`.
- Record `Product lane: <ID>` in the plan and on the work item. Product lanes own long-lived boundaries; numbered plans own one bounded delivery outcome.
- Use the lane's branch prefix and default worktree limit. Keep a bugfix from becoming a shadow architecture or feature lane.
- When two lanes need a shared source or documentation surface, record one primary writer and an explicit dependency or overlap before either agent edits it. Merge the provider contract before dependent consumers.
- Route field notes through `docs/dev/notes/README.md`. Notes preserve evidence; they are not branch custody, execution authority, or a second backlog.

## Branch Manuals

- Read [releasing](docs/agents/releasing.md) when preparing a formal release, changelog, or release-candidate install check.
- Read [Windows debugging](docs/agents/windows-debug.md) when reproducing a Windows-specific issue on the remote SSM instance.

## Scope

- `AGENTS.md` includes repo-local guidance plus the policy entry section.
- The durable policy body lives under `docs/dev/policies/`.
- Keep repo-specific commands, environment details, and operational caveats in this file or adjacent local docs.

## Tenant Boundary Reminder

- Keep tenant-scoped or user-scoped runtime state out of the product repo unless the repo's runtime-state policy explicitly says it belongs in a separately governed tracked state surface.
- Re-check boundary policy before copying runtime facts, artifacts, or fieldwork output into tracked repo files.

## Agent skills

### Issue tracker

Use this fork's GitHub Issues with bounded repository plans and execution receipts. See [tracker conventions](docs/agents/issue-tracker.md).

### Triage labels

Apply the explicit category and state role mapping, keeping lane and effect labels separate. See [triage labels](docs/agents/triage-labels.md).

### Domain docs

Use the existing single-context CONTEXT.md and applicable ADRs. See [domain documentation](docs/agents/domain.md) and [Codex conventions](docs/agents/codex-stack.md).
