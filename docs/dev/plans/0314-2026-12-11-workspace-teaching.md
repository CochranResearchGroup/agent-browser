# P314 responsive workspace and teaching

Status: CLOSED

Owner: ecochran76

Product lane: PL-BUGFIX

Spec and acceptance: https://github.com/CochranResearchGroup/agent-browser/issues/895

Integration branch p314/integration, base 7ada2e3ced0f549d6ff94a31d6f9381041a6d556. Checkpoint before 05:39 UTC December 12. All 12 delivery tickets and the parent spec closed after acceptance. Post-closure review follow-up is tracked in PR 916.

| Closed tickets | Merged change |
| --- | --- |
| 896 | Agent Browser PR 915, physical per-tab expiry and final browser exit |
| 897, 898 | Agent Browser PR 911, retention preview and scoped session Close |
| 899 | Agent Browser PR 912 and Remote View PR 1106, physical desktop health |
| 900 | Remote View PR 1108, viewer diagnostics |
| 901 | Agent Browser PR 914, installed browser picker |
| 902, 903, 904 | Agent Browser PR 911, recoverable launch, build selection and CDP switching |
| 905 | Agent Browser PR 913, desktop recording and optional narration |
| 906, 907 | Agent Browser PR 911, background interpretation, agent retrieval and revision |

The acceptance runs used disposable browser profiles. The picker painted in 183 ms with cached inventory and in 4.13 seconds cold. The physical CDP-free Brave launch took about 22–25 seconds to trusted input. Local video and narration interpretation published a procedure in 182 seconds. Running this workflow on the installed dashboard requires a configured vision gateway and speech backend. Deployment was outside this implementation batch.

## Post-closure review

Review compared the Agent Browser changes from 7ada2e3ce through 38497c5a8 and the Remote View changes from 34b62471 through 39954749f5 against spec #895 and the product contract.

- Standards findings covered interpretation worker concurrency, repeated full-history reads and a displaced JavaScript strict-mode directive.
- Spec findings covered unknown expiry eligibility during hold removal and a SiteGuide answer that replaced edits outside the disputed step.
- Remediation: https://github.com/CochranResearchGroup/agent-browser/pull/916 and https://github.com/CochranResearchGroup/remote-view/pull/1111

The progress-query fixture counted 115 SQLite VM operations for one visible pending draft at both 100 and 10,000 stored jobs. The prior history refresh used 11,846 and 1,180,046 operations respectively. The mounted browser regression also verifies a newly published guide replaces the previous revision in the open library.

## Implementation history


The legacy slots endpoint reports only ready or unavailable. Remote View discovery can return several records for one physical slot, including retained inventory. The health drawer therefore requests the physical-slot projection only on open or refresh. The companion provider checkout is /var/tmp/p314-rv-health (fix/p314-physical-health, base 34b62471). Dashboard implementation 9032d52f7 passed the mounted Chromium test for 33 ready and 31 stopped desktops, failed requested start, separate selected-display failure, and zero recurring network checks. Provider validation is pending.

Integration PR: https://github.com/CochranResearchGroup/agent-browser/pull/911
Physical-slot provider PR: https://github.com/CochranResearchGroup/remote-view/pull/1106

The tracker dependency API confirms 896 through 905 are independent. 906 requires 905, and 907 requires 906. Three worker slots are available. Start each queued issue in its own checkout as a slot opens. For 904, include Brave in actual mode verification: the existing browser_mode_inspection executable-name filter covers Chrome and Chromium. For 902, coordinate picker invocation with the 901 worker. For 898, retain the context-bound Teach and mode actions as toolbar ownership moves to the rail. For 900, the implementation belongs in Remote View.

Manual expiry worker commit e279b499e integrated as a38d504a4. Picker worker commit eaf7573cf integrated as ece10b87d, with receiver timing follow-up 093c7dd82 integrated as 86c2377c0. The combined launcher sends the explicit retention choice with the clicked build. Both mounted manual-launch and toolbar suites passed after resolving the shared UI and fixture conflicts.

#899 merged via Remote View PR 1106 (10904f575) and Agent Browser PR 912 (b4875645a). GitHub confirms closure. Provider suite: 706 passed, 39 ignored. Both strict Clippy runs, formatting, planning, docs, TypeScript and mounted health passed. #905 integrated at 785e352f7. Its Chromium Teach and workspace toolbar fixtures pass together with #896 and #901.

#900 provider PR 1108 contains 95976518. The native authenticated gateway test and actual clipboard passed with the candidate viewer assets. The release-bundled gateway test is queued. #905 PR 913 carries the separately mergeable capture changes. The combined branch includes the native window recovery, microphone retry, exact disposable profile lookup and cached picker instrumentation. Physical proof of #901 includes a trusted receiver click; the separately timed warm selection run remains pending.

#905 capture acceptance passed on the integrated candidate. The focused restart/attachment test passed. The opt-in owner test then read the real finalized recording through its private grant, verified media hashes and duration, recovered the selected native window's task, reopened the teaching draft and checked isolation from another user. The native permission tests used Chromium's synthetic microphone and automated first-use approval. The screen capture decoded both tabs' markers. The private media grant remains outside Git. #906 can start from the integrated capture contract when a worker slot becomes free.

The #902 lost-response run recovered the original operation, browser, task, and tab IDs after one launch POST. The physical receiver observed trusted input in one CDP-free Brave browser. The post-run census was empty. See https://github.com/CochranResearchGroup/agent-browser/issues/902#issuecomment-7643981051 for timings.

Run the isolated CDP relaunch and input check with `pnpm test:mode-relaunch-input --runtime-cli /absolute/path/to/candidate --chrome /opt/google/chrome/chrome --artifact-dir /absolute/new/evidence-directory`. It uses a private display, synthetic Remote View policy transport, two tasks in one Chrome browser, and actual X11 keyboard input. Each successful run writes `mode-input-evidence.json`.
