# Retained handoff after an unacknowledged input

Product lane: PL-BUGFIX

The older handoff implementation collapsed every activity-store refusal into `browser_session_activity_admission_conflict`. The November 13 report retained that token. It did not record which ownership check failed or whether the conflict was still current. Commit `5e018090d` preserved the underlying cause and supplied exact-task recovery. The successful later login cannot identify the cause of the original refusal. [Issue #684](https://github.com/CochranResearchGroup/agent-browser/issues/684) · [Earlier recovery work](https://github.com/CochranResearchGroup/agent-browser/issues/754)

## Public handoff and recovery

The synthetic operator and agent use an authenticated loopback Remote View and two retained browser tasks in one persistent profile. Chrome delivers one trusted click to the first task. The fixture observes a successful dispatcher reply and discards that reply before the MCP client receives it. The application counts the click independently. Public operation readback records the original request as `uncertain` with `retryAllowed=false`. The second task has a filled draft throughout.

The public `browser_handoff` call exercises the actual SQLite admission transaction under two controlled conditions.

| Condition held during handoff | Reported cause | Recovery observed |
| --- | --- | --- |
| Writing activity evidence fails before dispatch | `evidence_unavailable` | The refusal supplies an executable `browser_reconnect` status request addressed to the exact task. Status and original-operation readback succeed while the fault is held. |
| The admission reader sees generation 2 while the retained owner still records generation 1 | `current_desktop_changed` | Handoff refuses the mismatched target. The same exact-task status request remains executable. The test varies the reader’s observation in private fixture storage and keeps the physical desktop and authoritative owner document intact. |

After the fixture restores its admission reader and writer, public `browser_reconnect` observes the same task, browser, tab and target. A fresh interactive `browser_handoff` returns `operatorVisible.state=ready`. Chromium follows the opaque HTTPS handoff, connects to the native viewer, and displays the receiver color produced by the original click. The application still counts one click. The original operation remains uncertain, and the second task still contains its draft.

The installed binary and current candidate are exercised in separate fixture homes. The older installed schema lacks the compact selection projection used for the generation disagreement. Its receipt names that coverage limit. The current candidate exercises both conflicts. This test requires no private site, SMS, MFA challenge or change to an installed service.

## Validation evidence

The December 8 current-candidate run used Agent Browser SHA-256 `2bda52c46b34b0b6761117fb63505c29c08c787b6d3995a3973ff876bb6084e2` and Remote View SHA-256 `1261758839331d405c01555298e38ec215e44dd209ff7d28519d0ee015561a5c`. The final native-viewer receipt digest is `57433d1ad2bd05f221996691e39ad13eacc5041b7fb2e69359b9cfebf3b687f6`. Both refusals returned `task_retained` through the supplied status action. The owner remained `agent` at the same epoch during each refusal. Cleanup found zero active fixture processes, containers, networks or volumes.

The separately installed user generation, SHA-256 `9ec6017510019a4ebf65ec776ef822ec5d09c9558a2eb9a24dcdc52040a37348`, passed the end-to-end workflow in its own synthetic home. Its native-viewer receipt digest is `e4ca01ec15719af8c9804c1cb1b5fba24d50a0caa184206e8d868095cca02c4b`. The installed run exercised the unavailable writer, exact-task status and reconnect, same target, native displayed color, one original click and preserved peer draft. It recorded the older schema explicitly and its cleanup census was empty.

An earlier installed development run reached the synthetic click and admission refusal, then hit the five-minute worker deadline before recording a ready viewer. Its cleanup census was empty. That trial does not locate the cause of its delay.

## Repeat

Use `scripts/run-paired-native-viewer.py` with its pinned binary, browser, native provider and private fixture arguments, plus `--handoff-admission`. The resulting private receipt contains `handoffAdmission`, native readiness, independent receiver events and the cleanup census. The fixture sends the original acknowledged-by-the-browser click only once. All store fault injection stays inside that disposable home.

The existing SQLite owner regressions `ordinary_activity_rechecks_current_browser_identity_after_peer_publication` and `browser_activity_and_retirement_admission_are_mutually_exclusive` exercise actual changes published by a second owner and live retirement exclusion. Journal rows, retained task identities and the public recovery action remain available for diagnosis.
