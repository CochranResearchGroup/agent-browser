# Dashboard startup and human handoff

Product lane: PL-BUGFIX

Origin base `96908b503`. The coordinator owns the dashboard branch `fix/422-dashboard-assets` and combined review branch `fix/312-integrated-review` in `/var/tmp/ab422-delivery`. Both tickets can be diagnosed independently. The December 8 Central allocation began at 05:52 and checkpoints before 08:52.

| Ticket | Owner | Scope | State |
| --- | --- | --- | --- |
| #422 | Coordinator | Browser HTML/chunk timing, dashboard startup and post-install recovery | Closed in PR #865 at 06:12 Central. Two genuine exports reproduced the missing startup script. Chrome passed on all four patched workspace pages. The exact candidate passed the source-free workstation installation fixture and retired both fixture hosts. |
| #684 | route_check | Public retained-task handoff and admission recovery, isolated branch fix/684-handoff-admission | Closed in PR #866 at 06:20 Central. Current and separately installed native viewer acceptance preserved the original task, one dispatched click and a peer draft. The current candidate also classified changed desktop generation. |

Keep the installed dashboard intact during the diagnostic. Use an authenticated stock browser for public asset observation and private fixtures for generation swaps and retained-task effects. Integrate and verify each ticket, then perform one review of the combined change and one bounded TDD pass for its findings.


## Combined review and TDD

One code review covered baseline `96908b503` through integrated `58d6acdee`. Against the two issue contracts, native admission and recovery have current and installed evidence. The original October timeout and November MFA refusal remain unattributed. Standards review found the dashboard browser regression missing from local validation selection. Workflow review identified an additional recovery failure when a response remains open. The previously tested sign-in controls also warranted an assertion that an authenticated workspace reaches its navigator.

The single remediation pass reproduced both blockers. The selector CLI test failed to find the browser regression after the export build. Stock Chrome timed out waiting for Reload dashboard with the HTML response still open. The changed path selector now recommends the browser test after building, and recovery renders when the panel becomes available. The browser test covers all four dashboard routes and an authenticated synthetic workspace. This work uses private fixtures and requires no production restart.
