# Responsive handoffs and recoverable browser opens

Product lane: PL-BUGFIX

Spec [#832](https://github.com/CochranResearchGroup/agent-browser/issues/832). Integration branch `fix/spec832-integration`, base `57fdcac05`. Coordinator integrates serially. Checkpoint before 04:44 UTC December 6. Final broad review and findings-driven TDD pass are each reserved once after ticket closure.

| Ticket | Owner | Dependency | Progress and evidence |
| --- | --- | --- | --- |
| #833 | Coordinator | None | Closed via PR #839 on main 0c0826c60. Validated through 1fd682191 and the merged docs build passed. Product contract, glossary, field acceptance and policy hashes. Changed-document links, diff hygiene, policy wiring and 11 policy tests passed. |
| #834 | ticket834 | None | Closed via PR #842. Native viewer and MCP candidate verified independent switches, six enabled clicks, zero blocked clicks and continued human keyboard input. |
| #835 | ticket835 | None | Closed via PR #840 on main 27c13856f. The correlated viewer trace records 16 matched native input cases and four forced HTTP cases. Historical replay distinguished the control poll from a transport interruption. |
| #836 | ticket836 | None | Closed via PR #841. Public upgrade test at 4dedf96d2 replayed the original key twice, observed zero background replacements and launched one fresh Chromium. The recovery action includes hidden desktops. |
| Remote View #1062 | ticket835 (after #835) | None | Closed via Remote View PR #1063. The native diagnostic fixture distinguishes two host causes, retains them through restart, and observes zero new launches. Historical per-launch details were unavailable. |
| #837 | ticket836 (after #836) | None | Closed via PR #843 at f06deaf9e. Integrated journal suite checked 2,937 exact contracts, 2,266 reviewed candidates and 1,526 historical candidates. Dashboard observation, workspace formatting and clippy passed. |
| #838 | ticket834 (after #834) | #834, #835 | Closed via PR #845. Across both browser modes and transports, the receiving browser saw 12 clicks and 12 keys exactly once during the outage. Worst observed click paint was 435 ms and key paint was 538 ms. See the [paired acceptance report](../notes/0310-2026-12-06-paired-handoff-acceptance.md). |

Production deployment is outside the spec. Record validated source and installed observations separately. Keep private handoff URLs, identities, launch evidence and provider logs outside Git.
