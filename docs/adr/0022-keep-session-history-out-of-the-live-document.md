# Keep session history out of the live document

ADR 0007 gives each durable fact one owner and limits each transaction to the records it affects. It was written for Service State. The same rule now covers Browser Runtime, whose session document still holds live state and retained history together, so one click reads and rewrites months of unrelated records.

Browser Runtime will store each record on its own: live sessions, tabs, browsers, bindings and policies, as well as past actions, closed tabs, ended sessions, navigation events, handoff links and activity receipts. A page action may touch only its own target, policy, control and action records. The retention limits in ADR 0005 do not change.

This was revised on 2026-12-26. The first version kept all live state in one document, so each click would still have rewritten every live tab to update one activity time.

## Considered Options

- Shorten retention. This loses history and only delays the slowdown.
- Cache the parsed document. Several processes write the store, and every save would still rewrite it all.
- Move only history out. Clicks would still read and rewrite all live state.
- Store every record separately.

## Consequences

A test on a real host limits the bytes one click may read and write, at any store size. Until that limit is met, the whole-session counts may fall and must not rise. Code that needs history must ask for it explicitly. Changes that commit together today must still commit together. [Plan P320](../dev/plans/0320-2026-12-26-session-records.md) owns the migration.
