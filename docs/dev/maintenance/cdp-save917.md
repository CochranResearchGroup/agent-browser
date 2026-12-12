# CDP restart persistence diagnosis

Product lane: PL-BUGFIX
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/917
Branch: fix/cdp-mode-save-failure
State: OPEN, diagnosis Phase 1

The reported CDP-free to CDP restart closes its original browser, then stalls at
`launch_dispatched` with `browser_runtime_document_save_failed`. Same-operation
reconciliation and explicit relaunch recover the browser. They do not establish
or repair the underlying persistence failure. Runtime identities stay private.

The existing17 coordinator tests pass using a synthetic runtime. They do not
exercise the failing SQLite publication. Follow diagnosing-bugs: build a tight,
red-capable real-path loop before generating hypotheses. The retained operation
and failure journal omit SQLite details, so the operator authorized temporary
production diagnostics and disposable-profile reproduction.

Own temporary numeric-only SQLite error and fixed save-phase diagnostics,
privacy qualification, one preserving candidate installation and at most six
sequential disposable-profile round trips. Preserve the recovered original and
all peers. Do not inject database contention into production, replay website
submissions or silently expand the test population. If six cycles do not expose
the error, retain the missing signal and locally refine the feedback loop.

Build a minimal regression at the actual failing seam before behavioral repair.
Run focused Rust tests, Rustfmt and strict workspace Clippy. Seal the exact
production candidate and use the supported preserving install transaction with
fresh runtime custody/readback. No hosted CI. Remove temporary debug tags and
qualify the original scenario before claiming the underlying bug fixed.

Reuse the clean, merged844 checkout at fresh canonical main. Preserve the dirty
primary checkout and every unrelated lane. Source readiness, installed identity,
disposable workflow proof and original consumer acceptance remain distinct.
