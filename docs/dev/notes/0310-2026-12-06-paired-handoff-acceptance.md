# Browser handoff input and reconnect acceptance

Product lane: PL-BUGFIX
Owning work item: [Agent Browser #838](https://github.com/CochranResearchGroup/agent-browser/issues/838)
Disposition: accepted-evidence
Specification: [Agent Browser #832](https://github.com/CochranResearchGroup/agent-browser/issues/832)

## Native receiver and displayed pixels

A disposable Remote View installation ran the administrator latency fixture with
a real X11 application, separate browser viewers, and independent native-event
and screenshot readbacks. Both invocations used Remote View source
`89714036065f4c157853948ebb747e399a06b1b9`, executable SHA-256
`1261758839331d405c01555298e38ec215e44dd209ff7d28519d0ee015561a5c`.
Each row follows 100 pointer moves. Native times are from the click and key at
the receiving application. Paint times are the first composited screenshot
showing the corresponding color change.

| Transport | Clicks | Native click ms | Click paint ms | Keys | Native key ms | Key paint ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| WebSocket | 1 | 7.11 | 158.51 | 1 | 9.16 | 198.37 |
| Forced HTTP | 1 | 23.44 | 253.49 | 1 | 20.80 | 313.52 |

The fixture's StableTime upper bound on native delivery was 146.41 ms over WebSocket and 129.47 ms over HTTP.
Both preserved the connected transport on an inconclusive status read, kept a
second viewer view-only, discarded input attempted while disconnected, and
accepted a fresh key after reconnect. Reusing the slot with a confirmed new
generation left the old viewer unable to deliver its click. The new viewer
delivered its fresh key once. Input did not open the administrator ownership
file during the fixture's ownership-lock measurement. These are isolated
receiver observations. The handoff-mode resolver in this Remote View fixture
is synthetic.

Reproduce this portion in Remote View with
`tests/selective_control_native.py --administrator-latency --stable-time` and
the same command with `--http`. Supply a private free display, subnet, and the
installed Remote View, VNC and Chrome executable paths per its command help.

## Integrated Agent Browser outage

The [redacted receiver and paint trace](0310-2026-12-06-paired-handoff-trace.json) contains the click, key and transport readbacks for each stage.

The paired candidate was Agent Browser `ce34be6eeacf449878597db07e7d9aecc16f51c8`,
binary SHA-256 `081111ff81cedf78ae3775b08d8ef7864312be916e2ac6d57fad2179156a1d78`,
with the same Remote View executable as the native receiver test. The public MCP
opened a disposable target through its normal headed CDP workflow or its
CDP-free `manual_login` workflow. The latter's owned Chromium process had
neither a remote debugging port nor a pipe. The operator link redirected through
the real Agent Browser resolver into a real native viewer using the isolated
fixture's authenticated operator. Each trial kept the target application alive
and suspended every Agent Browser executable process in the private task
environment after binding and before first input. This included the public
handoff backend, the MCP process and the task daemon. The fixture verified
their stopped state in the OS and resumed them during cleanup.

The active viewer and a view-only peer attempted input on the same desktop.
The active viewer performed the first click and key, reloaded both viewers
during the outage and repeated them, then selected the same desktop in the
root viewer and repeated them again. The target application reported trusted
events to an independent local receiver. Each accepted click and key changed
the target's background to a different color. The observer sampled actual
composited screenshots until it saw that color. Receipt latency is an upper
bound through the target application's HTTP notification. The StableTime
bracket includes both receipt and observed paint. Timing starts after the
pointer burst, with the receiver page visible. Opening a new browser, first
application paint and handoff startup are outside this interval.

All four combinations delivered exactly one trusted click and one key per phase.
The passive peer delivered zero. No gesture triggered a native-control request
or a handoff rebind. The table shows the slowest measurement across the three
phases for each combination, rounded up to milliseconds. The last column
bounds elapsed time from before the action through its visible result using
StableTime.

| Browser mode | Transport | Click receipt ms | Click paint ms | Key receipt ms | Key paint ms | StableTime upper ms |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| CDP | HTTP | 46 | 435 | 119 | 538 | 711 |
| CDP | WebSocket | 25 | 226 | 30 | 271 | 431 |
| CDP-free | HTTP | 41 | 286 | 28 | 259 | 415 |
| CDP-free | WebSocket | 24 | 333 | 19 | 208 | 481 |

A separate CDP-free HTTP trial with the handoff backend suspended recorded a
key receipt at 222.48 ms, paint at 873.19 ms and a StableTime upper bound of
932.22 ms. This illustrates the run-to-run variation in this fixture.

The native viewer requested the optional browser-mode badge while the handoff
backend was unavailable. The private owner proxy answered 503 and the native
viewer received 503 on its mode endpoint. This identifies a
post-binding source of a 503 during otherwise successful human input. The
earlier authenticated failure while *resolving* a handoff reached a different
endpoint. Its cause on the original desktop remains unverified. The forced
HTTP viewer also abandoned reads during navigation and reconnect. The receiver
and visible-paint assertions apply to the connected view on either side.

Run `/usr/bin/python3 scripts/run-paired-native-viewer.py --help` for the
paired setup. Supply the Remote View checkout, the two candidate executables,
VNC tools, Chrome, a new private results directory, and a free test display,
VNC port and subnet. The adapter uses loopback ports 55440, 55441, 55444,
55446, 55447 and 55448. Its default owner port 55445 can be overridden. It
launches and removes the private Remote View resources. The local
`bound-outage-*.json` files include run-specific handoff identifiers and
belong in that private directory.

## Installed behavior and remaining findings

The [installed comparison](0310-2026-12-06-viewer-input.md) covers the
Authelia-protected public viewer, including ChromiumQ on desktop 23. It
compares direct and managed CDP-free windows and separates status flicker
from transport interruption. The candidate outage checks used isolated
desktops and the reviewed local Remote View executable. They establish no
production deployment or current explanation for a particular desktop 23
failure without its incident trace.

An additional CDP-to-CDP-free conversion on a retained private slot reported
`launch_absent` and `remote_view_pool_acquisition_readback_required`.
Read-only reconciliation kept the launch attempt count at one. The conversion
offered relaunch, select build, restore previous and reconcile. Direct
CDP-free browser open on the same fixture succeeded. The conversion recovery
is tracked in [Agent Browser #844](https://github.com/CochranResearchGroup/agent-browser/issues/844).
