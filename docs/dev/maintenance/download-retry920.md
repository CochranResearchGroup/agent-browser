# Download recovery and explicit retries

Product lane: PL-BUGFIX
Work item: https://github.com/CochranResearchGroup/agent-browser/issues/920
Branch: fix/download-retry-warning

An uncertain first attempt can leave a saved file and no acknowledgment.
Read the original frame and download GUID events, including queued completion
after a click timeout. If completion remains unknown, explain where to look
and warn about duplicates. Allow a new download immediately. An original
request ID stays a readback so a lost reply cannot silently cause a second
click. Keep file ownership checks and avoid replaying an upload.

Qualify with local Rust download, operation and recourse regressions, service
and client contracts, documentation checks and the sealed installer fixture.
Record published review, canonical provenance, preserving installation and
a disposable download retry in the linked work item. Keep the original site
and unrelated sessions untouched. Hosted CI and formal releases are outside
this repair.

## Installed acceptance, 2026-12-13

Closed through [PR 921](https://github.com/CochranResearchGroup/agent-browser/pull/921).
The reviewed source was `aa89a4cb9ca4a44d2175a8127e72a7484d81e6df` on
`60d202c31cb814f031581d0f3459970ef9b1ae3b`. The freshly fetched merge
`cb68d3ab37b49f532180a00c16205bdabe2d1f50` on origin/main contained that
commit with the identical Git tree. The operator requested the review, merge
and deployment. The author performed the published diff review.
The deployment ran under ecochran76 on the user-scoped Linux workstation.

The production build sealed executable inputs
`f30f16eb1ed011b89215ede180b852eefc75b8f253f4e8fcd256abbf5a1d23d8`
and binary SHA-256
`ba1f63b3519c27bb7045eeb1ed2e984e6caec44f92aceba846c0f6065bd3c4a5`.
Candidate inspection, install dry run, workstation fixture and service
collection smoke passed. The preserving workstation transaction was accepted.
The installed command matched the sealed digest. The final process comparison
retained every pre-install browser root by PID, start token and executable.
The two installed guidance copies received only the download changes.

On the previous version a disposable Chrome button with no download event
produced an instruction to inspect before retry. The same fixture against both
the sealed and installed repair returned a possible-duplicate warning and
immediate retry guidance. The second explicit click on the same button saved
the expected bytes at the requested path. Each run saw two clicks, one file
request and no remaining fixture processes. The original site was untouched.

Local Linux checks passed for the service model (452 tests), download (27),
service failure (24), and the non-download lost-reply control (1). Filters
overlap. Workspace formatting and strict Clippy, client checks, route and
workstation fixtures, policy wiring, changed links and the docs build passed.
The download subset of the journal validator covered 16 recovery entries.

Two broader checks failed identically on the unchanged base. The journal
inventory stopped at `browser_native_tab_binding_missing`. API parity reported
the existing skill size excess and two missing `openRequestId` declarations.
Install doctor passed with advisories for workspace binary drift and a missing
authenticated dashboard journey receipt. Outside the checkout only the dashboard
advisory remained. No dashboard acceptance is claimed.
