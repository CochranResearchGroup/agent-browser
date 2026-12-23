# P317 Installed Service State migration

Status: IN_PROGRESS

Product lane: PL-PLATFORM

Owner: ecochran76

[Spec 977](https://github.com/CochranResearchGroup/agent-browser/issues/977)
qualifies the installed upgrade from [P315](0315-2026-12-20-service-state.md)
under [ADR 0014](../../adr/0014-qualify-service-state-cutover-in-production.md).
The operator should be able to find a registered profile after first access
and resume verified work without manual JSON repairs or duplicate effects.

## Delivery and evidence

1. Qualify migration and record accounting (#978), maintenance and browser
   continuity (#979), and recovery diagnostics (#980) independently. Use only
   synthetic data in disposable homes. The integration owner coordinates
   documentation, shared validation and the cutover path. The maintenance
   worker owns admission and the recovery worker owns recovery checks.
2. After all three pass, #981 requires separate authorization for a coherent
   private copy. Isolate the rehearsal from providers and production writers.
   Keep raw records private. Explain every omission and retest serious defects.
3. After #981 passes, #982 requires explicit live authorization and a scheduled
   window. Verify candidate identity, compatibility, recovery evidence and
   first-access selection. Record interruption and handoff outcomes separately.
4. After #982, #983 requires 24 consecutive healthy hours with approved
   monitoring, normal workloads and a verified recovery generation. Use
   StableTime bounds. Restart the interval after verified remediation.

Keep destructive fault injection isolated. Preserve the original through
acceptance and recovery verification. Any removal needs a separate decision.
No live work follows from publication of this plan.

## Repeatable checks

Run `scripts/ci/sqlite-recovery.sh` for the source regressions. For installation
qualification, supply the same reviewed Linux candidate and Chrome executable
throughout the disposable workflows.

```bash
scripts/ci/sqlite-qualification.sh --bin /absolute/candidate --chrome /absolute/chrome
```

Require all checks and final executable digests to pass. A missing isolation
facility or browser leaves that workflow unverified. These checks count seeded
records only. They cannot establish production completeness.
