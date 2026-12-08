# Visible browser input under load

Product lane: PL-BUGFIX

A trusted click in a managed CDP-free Chrome window appeared on the operator display at 277 ms. Capturing the first matching Playwright screenshot took 1,035 ms. A direct Chrome click over HTTP showed the same pattern at 465 ms on the operator display and 1,061 ms for the screenshot. The independent StableTime upper bounds for the displayed clicks were 405 ms and 589 ms. The original acceptance criterion gives each click and key one second to reach the application and visibly paint. [Agent Browser #838](https://github.com/CochranResearchGroup/agent-browser/issues/838) · [Trace request #848](https://github.com/CochranResearchGroup/agent-browser/issues/848)

| Sample | Trusted application receipt | Target X11 pixel | Viewer canvas | Operator X11 pixel | Operator StableTime upper | Full screenshot | Screenshot StableTime upper |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Managed CDP-free Chrome, WebSocket click | 106 ms | 107 ms | 318 ms | 277 ms | 405 ms | 1,035 ms | 1,705 ms |
| Direct Chrome, forced HTTP click | 150 ms | 150 ms | 484 ms | 465 ms | 589 ms | 1,061 ms | 1,582 ms |

The 32 gestures in this reproduction shared an operator display, a Remote View server, a Chrome executable, and an X11 desktop. Eleven full-screenshot StableTime bounds exceeded one second. All 32 independent operator-pixel bounds qualified, with a maximum of 661 ms. Each arm followed the same 100 pointer moves. The fixture alternated managed, direct, direct, managed windows and repeated the comparison for both transports and managed browser modes. The fixture processes shared two logical CPUs. System one-minute load ranged from 59.7 to 74.0 on a 28-CPU host.

A later two-CPU repetition with exact window PID and anchored title checks qualified 31 of 32 actions. The remaining managed CDP-free HTTP click reached the application in 292 ms, changed the target pixel in 281 ms, appeared in the viewer canvas in 595 ms and reached the operator pixel in 783 ms. Its independent upper bound was 1,003 ms, so qualification remained open for that sample. Screenshot capture finished at 1,205 ms with a 2,019 ms upper bound. The direct and managed comparison at normal CPU affinity qualified all 32 actions, with a maximum operator bound of 409 ms.

The older managed WebSocket and HTTP screenshots at 1,094 ms and 1,393 ms remain in the evidence. Those runs recorded trusted application receipt and screenshots. Their actual operator-display times remain unknown. The new reproduction establishes that this same screenshot delay can occur on both window types after the operator has seen the result. [Timing evidence](0310-2026-12-07-viewer-input-paint.json)

## What the measurements cover

A separate authenticated X server displays the operator's headed Chrome. One independent Xlib process samples the target desktop. Another samples the corresponding operator-display pixel. A witness must see a different color before the input and then see the requested color within the deadline. The receiving application labels the trusted event with its origin window. The fixture verifies the foreground window and its PID. Direct Chrome uses a separate disposable profile and has no debugging transport.

The operator witness reads the configured StableTime service immediately after its pixel changes. The interval starts with a qualified service reading before the browser action. Its upper bound includes service call and scheduling uncertainty. Dispatch acknowledgement, the application event notification, native pixels, viewer canvas and screenshot capture use the same Linux monotonic domain for diagnostic timing. Each stage has its own observer. An observer can report later than a downstream observer.

The original handoff outage matrix now qualifies visible input using the operator pixel, preserves the screenshot and its own upper bound, and retains a failing timing in the fixture log. In the two-CPU rerun, all 24 gestures across first input, reconnect, and the root viewer qualified. The largest application receipt was 113 ms, largest operator-pixel bound was 502 ms, and largest screenshot bound was 1,210 ms. The Agent Browser owner was suspended. The second viewer retained view-only mode, the ordinary inputs caused zero ownership calls, and the cleanup census found zero fixture processes, containers, networks, or volumes.

A one-CPU sensitivity run qualified all 32 gestures, with a maximum upper bound of 945 ms. A separate one-CPU run completed 24 gestures. A direct Chrome HTTP click reached the application at 280 ms, appeared on the operator display at 983 ms, and had a 1,165 ms upper bound. The sample lacked two qualified readings before the last unpainted pixel, so its duration relative to one second remains unresolved. The remaining CDP-free HTTP case stopped before opening its receiver with `manual_login_native_window_unavailable`.

The Linux supervisor owns the authenticated operator X server separately from the timed browser process. The interruption and timeout tests verify that both the X11 lock and private authority file disappear after termination.

## Navigation to first frame

Navigation has a separate measurement from input on an established connection. The first cold handoff and the fresh-context comparison use the same solid-color receiver. Fresh clients navigate either to the native Remote View slot or through the opaque Agent Browser handoff. The server is warm for both matched entries. Their order alternates with transport. Native slot entry bypasses the initial Agent Browser handoff redirect. Both entries share the Remote View client and the same source desktop, where the client can still request the optional Agent Browser mode badge.

In the two-CPU comparison, direct native entry took 1,866 to 3,137 ms to show the receiver on the operator display. Agent Browser entry took 2,166 to 2,844 ms. Cold handoffs took 2,519 to 4,320 ms. The machine-readable evidence records individual observations and DOM timestamps. The WebSocket creation timestamp includes the rejected upgrade during forced HTTP fallback. The first tunnel message or successful HTTP tunnel response marks data or headers actually received. A lower bound uses qualified service readings after the click-induced navigation request and before a later unpainted X11 sample. In the separate outage matrix, a cold CDP-free HTTP handoff retained an unpainted pixel at least 2,599 ms into the navigation. Remote View owns the shared entry-path investigation. [Remote View #1080](https://github.com/CochranResearchGroup/remote-view/issues/1080)

## Reproduction

Run `pnpm exec node --test scripts/test-viewer-input-presentation.mjs` for the strict color, timeout and qualification checks. The test creates a private X server.

Run `/usr/bin/python3 scripts/run-paired-native-viewer.py --help` for the disposable paired fixture's binary, display, subnet and port arguments. The JavaScript and Python witnesses run against pinned binaries and can be changed and repeated without rebuilding Agent Browser or Remote View. Its default exercises the human handoff with Agent Browser unavailable. Add `--matched-input` for the direct and managed comparison. The selected installation requires Xvfb, xvfb-run, Xlib, xdotool, the configured StableTime client, and the existing native Chrome and Remote View fixture dependencies. Allow the fixture to finish cleanup between runs. In each results directory, `matched-input.jsonl` preserves individual gestures as they finish. The per-case JSON retains first-frame comparisons and both display and screenshot qualification. The timing evidence excludes session credentials, opaque handoff URLs and provider runtime state. [Timing evidence](0310-2026-12-07-viewer-input-paint.json)
