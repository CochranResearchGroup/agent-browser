# Keep session history out of the live document

ADR 0007 gives each durable fact one owner and limits each transaction to the records it affects. It was written for Service State. The same rule now covers Browser Runtime, whose session document still holds live state and retained history together, so one click reads and rewrites months of unrelated records.

Browser Runtime will keep live state in its document and store past actions, closed tabs, ended sessions, navigation events, handoff links and activity receipts as separate records. A page action may touch live state and its own records only. The retention limits in ADR 0005 do not change.

## Considered Options

- Shorten retention. This loses history and only delays the slowdown.
- Cache the parsed document. Several processes write the store, and every save would still rewrite it all.
- Store history as separate records.

## Consequences

Tests count whole-session reads and writes for one click. The counts may fall as records move out, and must not rise. Code that needs history must ask for it explicitly. Changes that commit together today must still commit together. [Plan P320](../dev/plans/0320-2026-12-26-session-records.md) owns the migration.
