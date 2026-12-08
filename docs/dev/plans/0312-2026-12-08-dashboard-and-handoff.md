# Dashboard startup and human handoff

Product lane: PL-BUGFIX

Origin base `96908b503`. The coordinator owns the integration branch `fix/422-dashboard-assets` in `/var/tmp/ab422-delivery`. Both tickets can be diagnosed independently. The December 8 Central allocation began at 05:52 and checkpoints before 08:52.

| Ticket | Owner | Scope | State |
| --- | --- | --- | --- |
| #422 | Coordinator | Browser HTML/chunk timing, dashboard startup and post-install recovery | Running. Two genuine build exports reproduce a missing boot chunk and a permanently unhydrated workspace. |
| #684 | route_check | Public retained-task handoff and admission recovery, isolated branch fix/684-handoff-admission | Running. Compare the existing #754 repair against the public MCP entry point. |

Keep the installed dashboard intact during the diagnostic. Use an authenticated stock browser for public asset observation and private fixtures for generation swaps and retained-task effects. Integrate and verify each ticket, then perform one review of the combined change and one bounded TDD pass for its findings.
