# Give each durable fact one owner

Rewriting an entire state document for a small change increases write cost and exposes unrelated work to a single damaged file. Move Service State to independently addressable SQLite records and update only affected records in each transaction. Assign one authoritative owner to each fact and make other views reconstructible.

## Database boundaries

Map existing ownership before migration. Prefer the existing Browser Runtime database for changes that must commit together if lifecycle, ownership and write contention permit it. Preserve protected lease and security boundaries. Physical placement remains open pending that investigation.

## Upgrade and retirement

Migrate existing installations automatically in a restartable, idempotent transaction. Preserve the source through verification and prevent older writers from changing superseded state after cutover. Once the replacement passes recovery and compatibility checks, retire legacy JSON writes. Migration readers and diagnostic exports may remain.
