# Exact terminal shutdown

- Product lane: PL-BUGFIX
- Work item: #183
- Branch: fix/terminal183-1524
- State: IN_PROGRESS

The operator needs a reviewed local shutdown that relinquishes Agent Browser
control without closing an explicitly preserved original browser. The original
browser, CDP endpoint, and occupied profile must independently survive. Close
requires positive browser ownership. Unresolved physical identities prevent
effects. Legacy drain and failed upgrade records remain observation evidence.

TERMINAL183 owns the workstation shutdown command, exact target and checkpoint
logic, their documentation, and qualification fixtures. [P239](../plans/0239-2026-10-12-failed-upgrade-preservation.md)
remains evidence for ordinary graceful owner exit. Native Remote View and its
services remain outside the operation. The worktree starts at
`b8ae58b6116b0b48d83db7536c86ca866df9664b`.

Source and provider-free qualification are admitted. A separately admitted
disposable local browser workflow must prove preservation and exact cleanup.
Production, external providers, shared runtime shutdown, and installation are
outside this packet.

## Qualification

The provider-free source checks passed 126 Lease Authority tests, 13 focused
terminal shutdown CLI tests, and two existing session transaction regressions.
The host reply test reproduces a fragmented reply exceeding the total attempt
budget. With a 250 ms test budget, the previous reader accepted a success
after 500 ms. The reader now checks the remaining budget before and after
each read. The same fragmented response succeeds within the ordinary budget.

The Lease Authority architecture check and its self-test now distinguish the
host-control dispatch journal in the included return tests from the protected
runtime-owner registry. The negative fixture rejects direct registry access.

Run the browserless check against a pinned Linux candidate without launching
Chrome or starting an MCP host.

```bash
AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD=/absolute/candidate/agent-browser \
node scripts/smoke-install-workstation-terminal-shutdown.js --browserless
```

The check requires an empty target inventory, rejects a wrong plan digest,
and verifies that the receipt identifies the failed transaction, malformed
drain and stale PID record. Replaying the completed plan must leave the
receipt bytes unchanged. Browser preservation requires the separate run below.

The isolated browser fixture uses a throwaway home, runtime socket, and
persistent profile. It creates failed upgrade and malformed drain evidence,
opens an ordinary local MCP task, applies the reviewed preserve plan, and
reapplies it observation-only. It independently compares the browser PID and
start identity, CDP WebSocket identity, and SingletonLock target. Final cleanup
uses pidfds for process identities captured in the fixture's nonce-bound
environment. Disposable browser acceptance is pending.

Run the fixture only when the disposable local-browser effects are admitted.
Pass absolute paths to one candidate executable and a reviewed Chromium build.

```bash
AGENT_BROWSER_SMOKE_AGENT_BROWSER_CMD=/absolute/candidate/agent-browser \
AGENT_BROWSER_SMOKE_BROWSER_EXECUTABLE=/absolute/browser/chrome \
node scripts/smoke-install-workstation-terminal-shutdown.js
```

Protected canonical claims still require the established claim-holder release or
administrator recovery. A running host lacking the terminal control
acknowledgement prevents apply. Record those gaps independently from the
source fixture results until the wider workstation behavior is qualified.
