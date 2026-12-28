# P320 Make a click touch only its own records

Status: OPEN

Roadmap: P320

Product lane: PL-PLATFORM

Owner: ecochran76

Branch: platform/p320

[Issue #1062](https://github.com/CochranResearchGroup/agent-browser/issues/1062) tracks delivery. GitHub owns current blocker and assignment state. This plan does not authorize installation or changes to a running service.

Revised on 2026-12-26. The first version trimmed the existing work and moved history out of the session document. This version starts from what a click needs and removes everything else from its path.

## Outcome

A click reads and writes a few small records. Its cost does not depend on how much is stored, live or old. No history is lost, and no completed action can run twice.

## What a click needs

| Step | Records | Size in one inspected store |
| --- | --- | --- |
| Find the target | One session, one tab, one browser | About 1.5 KB together |
| Check it is allowed | The task's host binding and policy; the browser's control state and automation switch | Under 1 KB each in the measured headless store |
| Check it has not run | One lookup by task and request | One row or none |
| Record that it is starting | One action row with its receipt lifetime, and an in-flight mark for the browser | One action averages about 1 KB. An earlier 7 KB figure was per task |
| Record the outcome | The same action row, the session and tab activity times, and the in-flight mark | The same rows |

That is a few reads by key and two small commits. The first commit must happen before input, so that a crash cannot lead to a repeat. A browser with a Remote View desktop also adds one activity receipt.

## Performance target

**Keep clicks fast and CPU and storage work small as history grows.** Aim for about 64 KiB read and 64 KiB written across client and host. Investigate sustained growth and report outliers. A single page crossing the target does not fail the run.

- The count covers every thread, reads made inside SQLite, WAL pages and the control file. Checkpoint copying and periodic cleanup are reported separately.
- A test clicks through a real client, host and browser on a small store and a large one, and reports latency, CPU and stored bytes on both. Test stand-ins cannot satisfy it.
- No whole-session load or save may run during a click, even if it meets the target on a small store.

## What happens today

The inspected store holds 3.95 MB of session state. About 98% is old links, past actions, closed tabs, ended sessions and navigation. With 3.6 MB of synthetic session state, after ticket 2, one click reads 69 MB and writes 14.6 MB.

A trace of one click on that store found nine full session reads in the host:

| Where | Full reads |
| --- | --- |
| Refresh before the click | 1 |
| Check before saving the activity time | 1 |
| Archive check during that save | 1 |
| The save itself, inside SQLite | 2 |
| Reload after the save | 1 |
| Policy and control checks on the browser worker thread | 3 |

The guard test from ticket 1 counts three of them. Its counter is per thread, its fixture replaces the browser worker, and it cannot see reads inside SQLite.

A click also touches records outside the session document:

| Record | Size in the inspected store | Use during a click |
| --- | --- | --- |
| Browser activity log, 4,096 entries | 4.1 MB | Rewritten for browsers with a Remote View desktop |
| Idle retirement ledger | 1.0 MB | Read during each session save |
| Control file, one per browser | 861 bytes at the median, 105 KB at most | Read and rewritten before and after input |

The launch custody ledger is 1.2 MB. The traced headless click read only a small record for its own browser. Ticket 5 must confirm the same for a Remote View browser.

### After ticket 3

Measured with a real client, host and headless browser, five traced clicks per store. Bytes are medians for client and host together, on files in the service folder.

| Store | Read | Written | Median click |
| --- | --- | --- | --- |
| Almost empty, 5 KB of session state | 926 KB | 60 KB | 77 ms |
| 3.5 MB of session state | 83.8 MB | 81 KB, 337 KB at most | 829 ms |

Writes fell from 14.6 MB because a save now writes only changed rows. Reads did not fall, because a click still loads the whole session several times. Ticket 4 removes those loads. The machine was busy, so the times are approximate; an earlier run gave 1,267 ms for the large store. Writes already come close to the target; ticket 4 must also find what the occasional larger write contains.

## After ticket 4

The headless test used disposable browsers, synthetic history and debug builds. Each row compares the first optimized version with the revision that stages activity by key and bounds receipt indexing. The runs alternated 30 clicks per binary and store. The load average varied from 79 to 81, so the timing difference needs another measurement under quieter conditions.

| Session state | Median click before and after | Median CPU before and after | 90th percentile before and after |
| --- | --- | --- | --- |
| 5 KB | 481 to 374 ms | 60 to 50 ms | 1,119 to 884 ms |
| 3.49 MB | 433 to 481 ms | 90 to 70 ms | 883 to 847 ms |

CPU fell on both stores. The large-store median rose and the 107 ms gap between stores exceeded the proposed 100 ms by 7 ms. A separate six-click run measured 299 and 340 ms. A repeat with another 30 clicks per arm measured 159 to 153 ms on the small store and 178 to 154 ms on the large one. Median CPU held at 40 ms on the small store and fell from 70 to 60 ms on the large one. Load varied enough that these runs do not establish a fixed latency guarantee.

The separate trace recorded five samples per action and store. Each pair gives the largest read and largest write in bytes across client and host, excluding checkpoint copies from writes.

| Action | Small store | Large store |
| --- | --- | --- |
| Click | 23,095 / 41,946 | 59,959 / 46,066 |
| Fill | 23,095 / 41,946 | 35,383 / 46,066 |
| Evaluate | 27,191 / 46,066 | 39,479 / 58,426 |
| Click after prolonged use | 27,191 / 41,946 | 35,383 / 46,066 |

These samples met the advisory target. Earlier traces caught larger reads during diagnostic maintenance and larger writes during SQLite page splits. The trace reports excesses separately and fails if measurements are missing.

The host records the pending action before input. For click, fill and evaluate it stages session and tab timestamps outside the cache and commits them with the outcome. A verified late success can replace an uncertain result after a client timeout. Seven recovery checks passed on the final candidate, including client exit, owner restart and physical loss. An earlier candidate lost its MCP connection during restart and a separate trace encountered a database lock.

The row change log uses SQLite row numbers. A warm host applies changed and removed rows. A pruned cursor or a change to the remaining history document still requires a consistent snapshot. The worker checks bindings before reading peer state for reconnect or desktop control. Unbound headless work skips peer records. A background pass processes at most 64 queued lifetime updates before advancing the clock. It archives completed actions on half-full tasks once their receipts are indexed. Admission still checks the hard capacity limit.

Ticket 5 owns the remaining control file and desktop activity work. Successful actions no longer accumulate in the control file. Failed and uncertain actions still need recovery evidence. The measurements above cover headless work only.

## Design

### One row per record

Each session, tab, browser, host binding, policy and action becomes its own row with a stable key. The row is the only authority. Ticket 3 replaces the `selection_live` and `selection_links` copies and their triggers with read-only views of the rows. Handoff links also become rows in ticket 3, because sharing a link already saves one record. Readers that need one browser, tab or task look up its row directly.

About 30 source files load or save the whole session. They do not all need to change:

- A full snapshot is still available, assembled from rows in one read transaction.
- Saving a full snapshot writes only the rows that differ, and fails if a changed row was also changed by someone else.
- Live state, a task's records and a full snapshot are separate types. The compiler then shows where a click could ask for too much, and missing history cannot be mistaken for empty history.

### The click path

1. The client looks up its task's route by key.
2. The host reads the target, policy and control rows. In one transaction it checks for an earlier copy of the request, then records the pending action and the in-flight mark.
3. Just before input, the browser worker reads the control, policy and automation switch rows again. This keeps protection against a person taking control or a policy change in between.
4. The browser performs the click.
5. The host commits the outcome, activity times, activity receipt and cleared in-flight mark in one transaction.

The host does both writes, so the client only reads. If the client loses its connection, it asks for the outcome by request ID. No record means the click was never started. Ticket 4 must first prove this against the recovery cases from #664. If a case needs the client to record the pending action, keep that write in the client as a third small commit against the same target.

The normal warm path applies rows changed since the last revision, including removals. Snapshot recovery remains necessary when the log no longer covers the revision.

### Rules that must hold

- **No repeated actions.** The key on task and request makes a second insert fail. Fingerprint, expiry, capacity and archived-result checks run in the same transaction. Pending and uncertain actions are never evicted to make room.
- **Human control wins.** The control check and in-flight mark must be atomic, as the control file's lock makes them today.
- **Changes that commit together today still commit together.** This includes session, activity and retirement publication.
- **A lost update is refused.** Two writers changing the same row cannot both succeed.
- **Retention does not change.** The limits in [ADR 0005](../../adr/0005-bound-browser-record-retention.md) stay as they are, and perpetual handoff links stay valid.

## Migration

- Raise the runtime database schema from 9 to 10 once, covering every record this plan moves.
- Before migrating, take a verified backup of the database and control files.
- Migrate in one transaction: copy the rows, compare counts and content digests by record type, remove the old documents, then raise the version. A failure or crash leaves schema 9 usable. A second run does nothing.
- Account for every record as preserved, or as expired under ADR 0005. Any unexplained difference stops the migration.
- Migrate when the new runtime host starts, after the old host has stopped. An ordinary client must not trigger it.
- Until ticket 6 lands, the branch creates new stores at schema 10 and refuses older ones with `browser_runtime_migration_required`, leaving them unchanged. This is one reason tickets 3 to 6 reach `main` together.
- Older binaries already refuse a newer schema. Running MCP clients from the old version get an error that tells them to reconnect.
- Once new actions are recorded, do not restore the older backup. That could forget a completed action and allow a repeat. Repair forward instead.

## Delivery

| Ticket | Result | Depends on |
| --- | --- | --- |
| 1. [#1067](https://github.com/CochranResearchGroup/agent-browser/issues/1067) Baseline and guard | Merged in PR #1075 | None |
| 2. [#1068](https://github.com/CochranResearchGroup/agent-browser/issues/1068) Stopgap | Merged in PR #1078. Clicks on a large store are about 11% faster; writes are unchanged | 1 |
| 3. [#1069](https://github.com/CochranResearchGroup/agent-browser/issues/1069) Live records and actions as rows | Row store, snapshot from rows, changed-rows-only saves, and the real-host cost measurement | 2 |
| 4. [#1070](https://github.com/CochranResearchGroup/agent-browser/issues/1070) Click path on rows | A headless click keeps work bounded as history grows | 3 |
| 5. [#1071](https://github.com/CochranResearchGroup/agent-browser/issues/1071) Activity, control and custody rows | A Remote View click keeps work bounded as history grows | 4 |
| 6. [#1072](https://github.com/CochranResearchGroup/agent-browser/issues/1072) History rows and migration | History moves out of the session document; schema 10 | 5 |
| 7. [#1073](https://github.com/CochranResearchGroup/agent-browser/issues/1073) Acceptance | Isolated comparison, then separately authorized installed checks | 6 |

Tickets 3 to 6 share the `platform/p320` branch and reach `main` together, so no release contains a half-migrated store. Ticket 4 requires complete measurements for both store sizes.

## Acceptance

Run small and large stores in rotation on the same host, with at least 20 clicks each.

- [ ] Click latency, CPU and bytes remain bounded as history grows, for headless and Remote View browsers.
- [ ] Doubling live tabs, retained history or activity receipts does not measurably change bytes per click.
- [ ] The large store's median click is within 100 ms of the small store's. This threshold is proposed.
- [ ] Fill and evaluate meet the same performance goals, apart from their own input and result.
- [ ] Replaying a finished, pending, uncertain, archived or expired request never repeats the action. A fresh identical instruction still works.
- [ ] Stopping the client or host at each step of a click leaves a correct finished, refused or uncertain result.
- [ ] A person taking control, or a policy change, after the first check still stops the click.
- [ ] Concurrent clients lose no records.
- [ ] Existing handoff links open, and history views and exports match their earlier content.
- [ ] Stopping migration at each step leaves a usable store with every record accounted for.
- [ ] A migration rehearsal passes on a private copy of a real store, kept outside the repository.

## Risks

| Risk | Response |
| --- | --- |
| Changing every whole-session user at once | Keep the snapshot adapter, and move only the click path off it first |
| A caller silently sees partial state | Separate types for live state, one task's records and a full snapshot |
| Moving the control file weakens human takeover | Keep one atomic check and mark; test takeover at each step before removing the file |
| Recording the pending action in the host weakens crash recovery | Prove the #664 cases first; otherwise keep the client write |
| Full snapshots become slower | Measure dashboard history and runtime reset |

## Not included

- Changing retention limits or deleting history.
- Resolving old in-flight marks. One inspected control file holds 534.
- Explaining the 12 to 35 second `stream status` wait. Check it again in ticket 7 and open a separate issue if it remains.
- Installing anything. Installed migration needs its own approval.

## Evidence

- The [timing comment on #1062](https://github.com/CochranResearchGroup/agent-browser/issues/1062#issuecomment-8096113223) has the first measurements and their limits.
- [PR #1078](https://github.com/CochranResearchGroup/agent-browser/pull/1078) has the comparison after ticket 2.
- The nine reads come from a debug build of `445246608` on an isolated host with 3.6 MB of synthetic history. SQLite queries were traced for one click.
- Record sizes come from a read-only look at one real store. No private records were copied into the repository.
