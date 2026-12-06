# Responsive handoffs and recoverable browser opens

Product lane: PL-BUGFIX

Spec [#832](https://github.com/CochranResearchGroup/agent-browser/issues/832). Integration branch `fix/spec832-integration`, base `57fdcac05`. Coordinator integrates serially. Checkpoint before 04:44 UTC December 6. The single broad review and its findings-driven TDD pass followed ticket closure.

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

The paired exercise also exposed [#844](https://github.com/CochranResearchGroup/agent-browser/issues/844), closed via PR #846. Mode conversion asked for spare capacity despite retaining its desktop. The public regression at 7a2078df9 verified one confirmed replacement on the original assignment, zero acquisitions by conversion, zero launches on read-only reconciliation, and native keyboard input at the receiving page. The original incident's missing request key prevents attributing a particular capacity response to that conversion.

## Post-closure review

The single review covered Agent Browser `57fdcac05...cb4502549` and Remote View `c92b55e8...080300ea`.

### Standards

Two blocking fixture defects were accepted. During outage restoration, a disappearing PID could interrupt restoration of other processes, and a reused PID could receive an unrelated signal. The paired runner's unbounded child wait could prevent provider cleanup or leave descendants running on interruption. The regression seams are restoration of several identified processes and termination of a real disposable worker group.

### Spec

One blocking product finding was accepted. The physical CDP input classifier covered simple clicks and keys but omitted commands that send input internally, including saved login, clipboard key gestures, download activation and compound UI actions. A custom wait expression could also mutate the page. The regression seam is the public action while an existing human block is in effect, with independent receiver evidence and an observational control.

The matched trial used a free reference desktop. This documented evidence limit prevents attributing the original Desktop 23 incident or its first regression date from this experiment. The historical 503 also lacks request-level attribution.

### Latency during the remediation run

[Issue #848](https://github.com/CochranResearchGroup/agent-browser/issues/848) retains two first-input failures during later CDP-backed runs on a loaded host. The receiver recorded a trusted event well before the first screenshot with changed pixels. These measurements include display delivery and screenshot observation after the native event.

| Transport and input | Native receipt (ms) | Visible paint (ms) | StableTime upper bound (ms) |
| --- | ---: | ---: | ---: |
| WebSocket click | 206.72 | 1,094.01 | 1,202.16 |
| WebSocket key | 74.14 | 372.71 | 548.55 |
| Forced HTTP click | 336.40 | 1,392.83 | 2,043.77 |
| Forced HTTP key | 106.53 | 945.13 | 1,134.33 |

Both clicks exceeded the one-second visible-paint objective. A separate WebSocket run passed. These results establish intermittency, and the exact cause of the post-receipt delay remains open.

A direct native-admin HTTP control painted the click at 221.75 ms and key at 276.22 ms. This sequential run used an X11 receiver and exited 1 on its separate ownership-lock assertion. The first native key arrived 22.82 ms after lock release. These timings supply a comparison only. The final private-resource census was empty.

### Findings-driven validation

Four real-process regression cases now cover missing or reused signal recipients, a stopped worker with detached descendants, parent death and interruption before provider teardown. Run `pnpm test:viewer-fixture-cleanup` with the same Linux interpreter as the native fixture. One CDP/WebSocket run delivered six trusted events and resumed all three Agent Browser processes. Five cleanup censuses found zero fixture-owned processes, containers, networks or volumes. Both displays and their listeners were released.

With the green arrow off, the authenticated public command fixture refused compound input before any receiver click. Three observation steps executed, and an explicitly enabled mixed batch delivered one fresh click. Application keyboard and pointer input stayed independent of agent admission. The recovery guidance lists structured observation alternatives for executable predicates.
