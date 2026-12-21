# Verify Service State migration through installed browser workflows

An isolated migration can succeed while the installed service still uses the old store. Complete migration acceptance only after the upgraded production runtime automatically migrates Service State on first access and verified browser workflows succeed on SQLite.

## Before cutover

Rehearse privately with an isolated, coherent copy of production Service State, including existing inconsistencies. Preserve the original and prevent external effects. Test concurrent access, restart recovery and abrupt termination in isolation. Confine destructive faults to disposable environments. A serious rehearsal defect blocks production cutover until corrected and verified.

Apply [recovery rules](0006-recover-service-state-after-interruption.md) to stale process identities, interrupted jobs, expired leases and obsolete attachments. Reconcile only what the evidence proves safe. Preserve uncertainty, avoid duplicate effects and restrict intervention to affected work.

## Production acceptance

Begin cutover at the scheduled time even when work remains active. Reject new requests before execution with an explicit, retryable maintenance response. Interrupt outstanding operations and restart managed services as needed. Preserve evidence of interrupted work and never automatically retry an external action whose outcome is uncertain.

Protect authenticated profiles. Keep browsers running where possible and reattach only after verifying ownership. Restart verified managed browsers when necessary without delaying cutover. Verify the selected store, profile acquisition, browser operation, session continuity and native Remote View handoff through narrowly scoped production checks.

Follow the [automatic upgrade decision](0007-use-transactional-records-for-service-state.md). Preserve the original authority before activation and recover automatically wherever safe. Once older writers are fenced, preserving the source does not permit resuming legacy writes. After activation, prioritize repairing or restoring SQLite. Reject any rollback that could silently discard later commitments.

Retain the protected JSON source through final acceptance and verification of a SQLite recovery generation. Any later removal requires a separate decision.

## Final acceptance

Account for every durable record as preserved, transformed, safely retired or unresolved. Unexplained loss blocks acceptance. Existing consumers must continue using supported CLI and API interfaces without client changes.

Monitor stale records, integrity, reconciliation failures and backup health continuously. Reconcile safe cases automatically and expose actionable diagnostics for unresolved conditions. Require 24 consecutive healthy hours of monitored production operation following cutover, including ordinary scheduled workloads, without unexplained state loss or migration-related failures. After a migration-related failure, restart the observation period once remediation is verified. Record cutover and final acceptance separately.

Keep migration, reconciliation, recovery and compatibility checks as regression and installation acceptance gates for every future Service State upgrade.

This decision defines acceptance criteria. Installation, production access and cutover require separate operational authorization.
