# Auth406 retained journey bridge

Product lane: PL-AUTH. Work item: [Auth409](https://github.com/CochranResearchGroup/auth-receipts/issues/409).
Specification: [Auth406](https://github.com/CochranResearchGroup/auth-receipts/issues/406).
Base: `2817e3bae17512a8b90e80d1c7391ce744dae224`.
Branch: `auth/auth406-journey-bridge`. Target: `main`.
State: OPEN. Owner: parent Auth406 coordinator. Review date: 2026-11-15; next review: 2026-11-16.

The connected Browser Auth helper now forwards Auth's retained begin, inspect,
stop and resume operations, including the original request timestamp. Existing
credential and discovery paths are unchanged. Browser does not implement another
login coordinator.

Intervention uses Browser's existing hosted takeover before Auth stop. A failed
helper cannot veto the Browser hold. The result preserves pending outcomes and
reports stop uncertainty; it never automatically returns control, grants input,
replays an original action or claims a per-agent lease. Existing low-level
Browser recovery remains available. Auth's driver must honor stop at effects.

## Validation evidence

- Actual RED: `node scripts/test-hosted-auth-helper.js` failed because
  `client.beginJourney` did not exist.
- GREEN: the same script covers retained operation arguments, Browser takeover
  before stop, original pending input identity, unavailable Auth, wrong Browser
  identity and unconfirmed takeover. No credential-use call or Browser input is
  introduced by the new methods.
- Existing channel-discovery, hosted credential-follow and enrolled-helper
  scripts pass. TypeScript hosted/enrolled consumers compile.
- Docs production build passes (44 routes).
- Policy wiring, its11 checks, documentation links and Remote View handoff
  guidance pass. Direct `rustfmt --check --edition 2021 cli/src/output.rs` passes.
  The normal wrapper fmt request was cancelled before execution while awaiting
  memory-pressure admission; full workspace fmt/Clippy are NOT qualified here.
  The changed Rust source is static CLI help only; final batch gates remain due.
- Source-only producer installation seam. Real Auth integration, installed
  behavior, actual provider access and the 60-second target are separate gates
  owned by the Auth406 integration ticket.

The checkout is isolated from the canonical source and existing lane checkouts.
No production browser, service or message state was touched. The existing
repository portfolio is retained, including historical missing-worktree records.
No candidate is pinned to this checkout. Retain it for integration custody;
remove only after the coordinator verifies patch/commit preservation.

One whole-branch standards/spec review and bounded findings remediation belong
to the coordinator after integration, not a second per-component review loop.
Memory disposition: forbidden, by the current task's explicit no-write boundary.

Coordinator integration clarification: ordinary caller-owned Auth journey intent needs no separate delegation; `delegationId` is optional for existing owner-delegated transfer. Client type/consumer updated accordingly; no Rust/help/runtime logic changed. Prior fmt/Clippy proof applies unchanged to the Rust tree; final TypeScript consumer check covers this additive declaration.
