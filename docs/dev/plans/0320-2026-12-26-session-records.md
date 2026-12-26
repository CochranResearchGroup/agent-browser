# P320 Store browser session records separately

Status: OPEN

Roadmap: P320

Product lane: PL-PLATFORM

Owner: ecochran76

Branch: platform/p320

[Issue #1062](https://github.com/CochranResearchGroup/agent-browser/issues/1062) tracks delivery. GitHub owns current blocker and assignment state. This plan does not authorize installation or changes to a running service.

Source read: `origin/main` at `e84d2b2cd`.

## Outcome

A click costs the same after months of use as it does on a new installation. No history is lost, and no completed action can run twice.

## Problem

Measured on 2026-12-26 with the installed binary, synthetic history and headless Chrome:

| Session document | Click p50 | Click p90 | Read per click | Written per click |
| --- | --- | --- | --- | --- |
| 6 KB | 334 ms | 723 ms | 0.7 MB | 0.1 MB |
| 3.6 MB | 3,418 ms | 5,064 ms | 108 MB | 14.6 MB |

The click itself adds under 1 KB. The rest comes from keeping live state and history in one JSON document, `browser_session_state`.

What the source shows on the click path:

1. The MCP client loads the full document to find the task's transport (`address_task_command_impl`).
2. It loads it again to look for an earlier copy of the request (`task_operation_snapshot`).
3. It loads, clones and saves the full document to record the pending action (`begin_inner`), then again to record the result (`finish`).
4. Each save also reads the previous document and parses both versions to move old history into the archive (`browser_terminal_history::prepare_json`).
5. Each save fires triggers that rebuild the live projection and compare all handoff links (`browser_selection_index.rs`).
6. The runtime host loads the document before a command to detect changes made by other processes (`refresh_before_ordinary_command`).

On browsers with a Remote View desktop, the host also rewrites the 4,096-entry activity log.

Ticket 1 counted this work with a repeated click in test fixtures. The client reads the whole document eight times and writes it twice. The host reads it six times and writes it once. Two client reads address the task, one looks up the request, three confirm the browser process identity and two belong to the saves. The host refreshes four times before one action, then reads before and after its save. Ticket 2 should remove the repeated refreshes and identity reads as well as the reads listed above.

## Existing decisions to keep

- [ADR 0005](../../adr/0005-bound-browser-record-retention.md) already sets retention: seven days for navigation events and completed operations, thirty days for tab and session summaries, a 64 MiB diagnostic budget, and indefinite validity for existing perpetual handoffs. This plan does not change those limits.
- [ADR 0007](../../adr/0007-use-transactional-records-for-service-state.md) requires one owner per fact and updates limited to affected records. It was written for Service State. Ticket 1 records that the same rule now covers Browser Runtime.
- The database and its single writer stay. Changes that commit together today must still commit together.

## Design

### Where each record lives

| Record | Today | After |
| --- | --- | --- |
| Live browsers, sessions, tabs, claims, policies | Session document, copied to `selection_live` | Session document, which now holds live state only |
| Past and pending actions | Session document, with overflow in `task_operation_archive` | One row per action, keyed by task and request |
| Handoff links | Session document, copied to `selection_links` | One row per link; the row is the authority |
| Closed tabs, ended sessions | Session document, with overflow in `terminal_history_archive` | One row per record |
| Navigation events, daily summaries, compaction events | Session document | One row per record |
| Task artifact references | Session document | One row per reference |
| Browser activity receipts | One 4,096-entry JSON array | One row per receipt, with the same limit |
| Idle retirement and launch custody ledgers | Separate documents | Unchanged in this plan |

The live document was about 0.2 MB in the inspected store. Splitting it further is deferred unless acceptance shows that it still matters.

### How a click works afterwards

1. Read the live document and this task's rows.
2. Insert the pending action row and its receipt lifetime in one short transaction.
3. The host performs the click. It reloads live state only if a stored revision number changed.
4. Update the same row with the result.

### Rules that must hold

- **No repeated actions.** The primary key on task and request makes a second insert fail. The existing fingerprint, expiry and archived-result checks run in the same transaction. Pending and uncertain actions are never evicted to make room.
- **Same transaction boundaries.** Action records commit with their receipt lifetimes. Session, activity and retirement publication remain atomic.
- **History-aware code stays correct.** Runtime reset, lost-task retirement, reconciliation and dashboard history read rows explicitly. A full snapshot stays available for those callers, assembled in one read transaction.
- **Hot paths cannot regress quietly.** A full snapshot during a click fails a test, using the existing `SESSION_SNAPSHOT_READS` counter.

## Migration

- Raise the runtime database schema from 9 to 10 once, covering every record type in the table.
- Before migrating, take a verified database backup.
- Migrate in one transaction: copy the rows, compare counts and content digests by record type, remove the history from the document, then raise the version. A failure or crash leaves schema 9 untouched. A second run does nothing.
- Every record must be accounted for as preserved, or as expired under ADR 0005. Any unexplained difference stops the migration.
- Older binaries already refuse a newer schema, so they cannot write the old layout afterwards. Running MCP clients from the old version will get an error and need reconnecting. That error must say so plainly.
- Migrate when the new runtime host starts, after the old host has stopped. An ordinary client must not trigger it.
- After new actions are recorded, do not restore the older backup. That would forget completed actions and could allow a repeat. Repair forward instead.

## Delivery

| Ticket | Result | Depends on |
| --- | --- | --- |
| 1. [#1067](https://github.com/CochranResearchGroup/agent-browser/issues/1067) Baseline and guard | Benchmark script in the repository, with fresh and large stores; full-read and bytes-written counters; ADR note | None |
| 2. [#1068](https://github.com/CochranResearchGroup/agent-browser/issues/1068) Quick relief, no schema change | Narrow the reads in steps 1, 2 and 6, and parse history once per save | 1, PR #1064 |
| 3. [#1069](https://github.com/CochranResearchGroup/agent-browser/issues/1069) Action rows | Pending and finished actions stored as rows | 2 |
| 4. [#1070](https://github.com/CochranResearchGroup/agent-browser/issues/1070) History and handoff rows | Closed tabs, sessions, navigation, artifacts and links stored as rows | 3 |
| 5. [#1071](https://github.com/CochranResearchGroup/agent-browser/issues/1071) Activity receipt rows | Desktop browser activity stored as rows | 2 |
| 6. [#1072](https://github.com/CochranResearchGroup/agent-browser/issues/1072) Migration | Schema 10, backup, digests, interrupted-run and old-client tests | 3, 4, 5 |
| 7. [#1073](https://github.com/CochranResearchGroup/agent-browser/issues/1073) Acceptance | Isolated comparison, then separately authorized installed checks | 6 |

Ticket 2 can ship alone. It reduces reads, but every save still rewrites the document, so clicks will still slow down as history grows.

Tickets 3 to 6 share one integration branch and reach `main` together, so no release contains a half-migrated store.

## Overlaps

- PR #1064 (#664) is open and changes `mcp/task_operations.rs`, `browser_task_operations.rs`, `browser_task_investigation.rs` and `browser_session_host.rs`. Land it first. It lets the browser owner record results, so ticket 3 must support both writers.
- PRs #868, #733 and #620 also touch these files and appear older. Decide whether each is still wanted before ticket 3.
- P319 (#1030) does not touch the session store files.

## Acceptance

Run fresh and large stores in rotation on the same host, with at least 20 clicks each.

- [ ] Large-store click p50 is no more than 100 ms above the fresh store's p50. This threshold is proposed.
- [ ] Doubling retained history does not measurably change bytes read or written per click.
- [ ] A click performs no full-history read and writes under 256 KB. This threshold is proposed.
- [ ] The same holds for a browser with a Remote View desktop.
- [ ] Replaying a finished, pending, uncertain, archived or expired request never repeats the action. A fresh identical instruction still works.
- [ ] Killing the process at each migration step leaves a usable store with every record accounted for.
- [ ] Concurrent clients on different tasks lose no records.
- [ ] Existing handoff links open, and history views and exports match their pre-migration content.
- [ ] A migration rehearsal passes on a private copy of the real store, which stays outside the repository.

## Risks

| Risk | Response |
| --- | --- |
| A caller silently sees empty history | Use separate types for live state and full snapshots, so the compiler finds each caller |
| Concurrent edits are lost when the host merges changes | Keep the existing reconciliation; add two-writer tests before changing it |
| Full snapshots become slower | Measure dashboard history and reset; page large reads |
| Upgrade interrupts running clients | Clear reconnect message, tested with an old client |

## Not included

- Changing retention limits or deleting history.
- Splitting the live document or custody ledgers further.
- Explaining the 12 to 35 second `stream status` wait. Track it separately if it remains after ticket 2.
- Installing anything. Installed migration needs its own approval.

## Baseline evidence

Results, method and limits are in the [timing comment on #1062](https://github.com/CochranResearchGroup/agent-browser/issues/1062#issuecomment-8096113223). The history was synthetic. Ticket 1 adds the benchmark to the repository.
