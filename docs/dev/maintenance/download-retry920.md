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
