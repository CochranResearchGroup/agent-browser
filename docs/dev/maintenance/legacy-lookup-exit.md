# Interrupted lookup without a worker record

Product lane: PL-BUGFIX

A Chromium update could not refresh the managed runtime because two
profile lookups from a previous boot still appeared active. Both jobs
were already running in the legacy snapshot without a worker or terminal
receipt. The SQLite migration preserved this evidence.

The service overwrites the submitted connection ID at admission. The
connection host dispatches the in-process profile query. For this single
read-only action, an ended service connection host can establish interruption
when the job predates worker records. An ordinary disconnect is insufficient.
Require matching job, request and action provenance, a valid service host
identity, no worker record and no conflicting completion evidence.

Check that reconciliation preserves live, ambiguous and effectful jobs,
records interruption once, and does not repeat the query. Preserve the
separate Chromium deployment stop until an installed service readback
shows no active jobs and the restored browser is verified.

## Local validation

On base 986e228f6 the focused service_jobs suite reproduced the missing
interruption (16 passed, one failed). The same command passed all 17 tests
after the change. This is source evidence only. The installed service
still requires a reviewed upgrade and a fresh service job readback.
