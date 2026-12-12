# P314 responsive workspace and teaching

Status: OPEN

Owner: ecochran76

Product lane: PL-BUGFIX

Spec and acceptance: https://github.com/CochranResearchGroup/agent-browser/issues/895

Integration branch p314/integration, base 7ada2e3ced0f549d6ff94a31d6f9381041a6d556. Checkpoint before 05:39 UTC December 12. Final review and remediation are reserved until ticket closure.

| Ticket | State | Owner and write scope |
| --- | --- | --- |
| 896 | running | expiry896, p314/896, launch policy and expiry |
| 897 | pending | Tab retention rail |
| 898 | pending | Rail actions |
| 899 | running | Coordinator, native health source and drawer |
| 900 | pending | Remote View diagnostics overflow |
| 901 | running | picker901, p314/901, installed picker and build discovery |
| 902 | pending | Pending launch |
| 903 | pending | Custom executable and build switching |
| 904 | pending | CDP relaunch |
| 905 | running | teach905, p314/905, recording integration |
| 906 | pending | Depends on 905, interpretation |
| 907 | pending | Depends on 906, guide discovery and revision |

Worker checkouts use /var/tmp/p314-N. Coordinator owns shared integration and cross-ticket validation. Tracker closure follows acceptance.

## Native health source

The legacy slots endpoint reports only ready or unavailable. Remote View discovery can return several records for one physical slot, including retained inventory. The health drawer therefore requests the physical-slot projection only on open or refresh. The companion provider checkout is /var/tmp/p314-rv-health (fix/p314-physical-health, base 34b62471). Dashboard implementation 9032d52f7 passed the mounted Chromium test for 33 ready and 31 stopped desktops, failed requested start, separate selected-display failure, and zero recurring network checks. Provider validation is pending.
