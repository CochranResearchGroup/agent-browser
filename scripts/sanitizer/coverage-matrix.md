# P319 Agent Browser channel coverage

The synthetic fixtures open one disposable Chromium page using a restricted
redemption service and a supervisor-selected Agent Browser session. The owner
changes effective settings in the settings store. Observation requests carry no
integration choice, browser target, original-access grant or shared rule.

## Client entry points

| Entry point | Protected fixture | Integration disabled fixture | Remaining gate |
| --- | --- | --- | --- |
| Ordinary installed CLI in an enrolled disposable runtime | Open, same-target Continue, protected snapshot and safe click, then Close | Same lifecycle with the owner’s ordinary browser handlers | Production host mounting and wider CLI channel coverage |
| Ordinary installed native MCP in an enrolled disposable runtime | Task-bound lifecycle and page operations with native MCP envelopes | Same task-bound lifecycle without the shared Sanitizer | Production host mounting and wider MCP channel coverage |
| Agent Browser CLI with the supervisor's session socket | Sanitized accessibility, DOM text and markup, title/URL, masked image, usable click and stale-ref rejection | Unprocessed snapshot and evaluation; re-enable blocks evaluation on the same page | Installed launcher and profile admission |
| Agent Browser native `mcp serve` with the supervisor's session socket | Restricted `browser_*` catalog, native `success`/`data` replies for snapshot, DOM and click, inline protected JPEG, and typed refusals | Ordinary snapshot; re-enable invalidates protected references | Installed MCP host must launch the selected supervised session. Path-based captures, task lifecycle and archive endpoints are outside this session |
| Supervised Node MCP stdio | Bound tool requests, same protected observations and action; unsupported tools withheld | Snapshot and evaluation return ordinary results; tool catalog describes evaluation only when disabled | Deployed supervisor selection |
| Supervised HTTP on its private Unix socket | `POST /protected` only; same protected result and action; no-store | Same request uses ordinary dispatch; evaluation restored | General Service HTTP and installed routing |
| JavaScript `createProtectedClient` | Actual private socket call, same protected observations and action | Ordinary snapshot and evaluation | Other `@agent-browser/client` Service endpoints and package deployment |
| Dashboard `POST /api/exec` on the supervised private Unix listener | Verified ingress principal bound to the same session directory as the gateway. Snapshot, DOM and image protected, and sanitized click works. Wrong principal, foreign directory, raw endpoint and operator routes refused | Same authenticated endpoint returns ordinary snapshot and evaluation until re-enabled | Installed dashboard ingress and per-task private directory custody. The global dashboard listener serves a different boundary |
| Background `protected-client.mjs job` | One-shot Node process dispatches each request to the same session gateway; unsupported operations refused | Ordinary snapshot and evaluation | Native queued tools route to the daemon, and job retrieval reads retained Service State. Both need a job-to-session admission and delivery binding |
| ASBA using Agent Browser | The enrolled Agent Browser lifecycle emits existing `browser_open`, `browser_continue` and `browser_close` reply shapes with exact task addressing | The same task lifecycle supports ordinary observations with integration disabled | Exercise the actual SDK adapter and its reviewed provider selection under asba-sdk#265 |

## Channels and retrieval

| Channel | Synthetic evidence |
| --- | --- |
| Accessibility and DOM | A sensitive synthetic marker is replaced, the public control remains visible, and a sanitized element reference can be used to click once. |
| URL and title | A page with marker-bearing title and URL yields transformed fields. A thrown authorization error yields only a refusal. |
| Images | JPEG is decoded and checked for the expected masked region. Metadata is checked from the same response. Destination paths are refused in protected mode. |
| Console, errors and network | Chromium records real synthetic console messages, a thrown page error and a network request. Fixture ordinary retrieval returns the records; enabling protection on the same session withholds subsequent reads. All five supervised adapters refuse these operations in protected mode. |
| Download, artifact and history | Chromium downloads synthetic bytes and creates a history entry while disabled. Fixture ordinary retrieval establishes the marker was retained. Protected requests withhold the prior bytes, artifact reference and history record. The fixture ordinary callback supplies retained data, so installed job, artifact and history stores still need separate acceptance. |
| Pending output and outages | The gateway and restricted broker own policy and delivery. The suite withholds disconnected protection and uses the owner switch to recover ordinary automation. It does not replay failed actions. |

Use the synthetic prerequisites in [Local qualification](README.md#local-qualification).
Set both `P318_CLI` and `P319_CLI` to the reviewed branch executable and use a
short private temporary directory. Run `test_clients` and `test_secondary`
through unittest with `scripts/sanitizer` in `PYTHONPATH`. Installed acceptance
also needs an ASBA consumer, native scheduler and archive paths, and real
authenticated ingress bound to an admitted session. No installed acceptance
is implied by this matrix.
