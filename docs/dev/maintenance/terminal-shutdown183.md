# Exact terminal shutdown

- Product lane: PL-BUGFIX
- Work item: #183
- Branch: fix/terminal-shutdown-183
- State: CLOSED

The operator needs a reviewed local shutdown that relinquishes Agent Browser
control without closing an explicitly preserved original browser. The original
browser, CDP endpoint, and occupied profile must independently survive. Close
requires positive browser ownership. Unresolved physical identities prevent
effects. Legacy drain and failed upgrade records remain observation evidence.

TERMINAL183 owns the workstation shutdown command, exact target and checkpoint
logic, their documentation, and qualification fixtures. [P239](../plans/0239-2026-10-12-failed-upgrade-preservation.md)
remains evidence for ordinary graceful owner exit. Native Remote View and its
services remain outside the operation. The original implementation started at
`b8ae58b6116b0b48d83db7536c86ca866df9664b`.

Source, provider-free checks and the admitted disposable Chrome workflow
qualified the bounded operation.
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
environment. Chrome 157 passed the isolated acceptance on December 24, 2026.
The Linux debug candidate SHA-256 was
`04d0520022c0dde229583ec7e01f7afb5f6189f383ba2980291eabf5bef3d9fc`.
The original browser, endpoint and lock survived host retirement and replay.
The runtime store released the sessions while tracking external occupancy.
An independent census found zero matching processes and empty private
temporary and shared memory directories. The host scan could not inspect
81 process entries. The fixture had private PID and network namespaces.

The first setup timed out before shutdown. A longer setup allowance exposed
Chrome closing HTTP/1.0 requests without a response. The probe now reads
the declared HTTP/1.1 response body within the original shutdown budget.
The first successful preservation left temporary files. The fixture now
contains Chrome scratch files inside its home and checks process birth
through exit before removing that home. The final run passed all checks.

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

## Postclosure source follow-up

The December Chrome preservation fixture ran in an isolated namespace with
empty managed user unit inventory. A live managed systemd unit now produces
`terminal_shutdown_exact_systemd_stop_unavailable:<unit>` during planning.
The systemd stop request addresses a mutable unit name. A replacement can take
that name after invocation readback. Active timers and services require an
invocation-bound retirement mechanism before this workflow can apply to them.

Runtime hosts must advertise deadline-bound preparation. Client and host use
one monotonic deadline in the same Linux time namespace. An authorized host
that begins preparation and cannot establish completion retains a fence tied
to the original plan. A same-plan retry can verify a completed preparation
and reports uncertainty for a partial one. Failed upgrade history stays
advisory, including when its directory is unavailable. Physical process,
listener and authority readbacks still govern completion.
