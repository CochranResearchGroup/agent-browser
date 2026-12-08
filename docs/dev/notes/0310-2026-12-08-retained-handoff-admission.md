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

## Repeat

Use `scripts/run-paired-native-viewer.py` with its pinned binary, browser, native provider and private fixture arguments, plus `--handoff-admission`. The resulting private receipt contains `handoffAdmission`, native readiness, independent receiver events and the cleanup census. The fixture sends the original acknowledged-by-the-browser click only once. All store fault injection stays inside that disposable home.

The existing SQLite owner regressions `ordinary_activity_rechecks_current_browser_identity_after_peer_publication` and `browser_activity_and_retirement_admission_are_mutually_exclusive` exercise actual changes published by a second owner and live retirement exclusion. Journal rows, retained task identities and the public recovery action remain available for diagnosis.
