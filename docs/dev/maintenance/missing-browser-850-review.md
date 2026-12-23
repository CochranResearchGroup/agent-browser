# Missing browser recovery review

Fixed point: 39dc094ebfa9de3ddee5c50b1f637343d53461bd.
Candidate: fix/missing-profile-executable, issue #850.
One Standards pass and one Spec pass, performed serially in the primary session.
The issue and maintenance plan define the bounded outcome. AGENTS.md, policies
0042/0050/0054 and ADR 0001 define the relevant standards and ownership seam.

## Standards

One accepted fixture portability finding was corrected: the new process-adapter
preflight test now uses the current test executable instead of assuming a Linux
Python installation. It still tests the actual runtime interface and preserves
its profile marker and unavailable-path red assertion.

The broader runtime gate also exposed an unchanged synthetic-launcher oracle
that recorded read-only version probes as profile launches. The fixture now
answers `--version` separately. Its startup-profile, peer-process and restart
assertions remain unchanged; the first failing gate remains recorded evidence.

The build resolver is shared by discovery and the existing owner recovery path.
No new viewer, access authority, profile-reset mechanism or implicit browser
fallback was added. Formatting and strict workspace Clippy passed as separate tool gates.

## Spec

No unresolved blocking findings. Local executable preflight precedes retained
recovery custody and provider effects. The registered failure leads to public
build inspection, which offers structured commands for the current ready
ChromiumQ manifest and supported installed alternatives. Readiness is rechecked;
inspection does not change the pin, original tasks, provider or profile bytes.
The existing explicit named-profile recovery path performs the selected effect.

Linux Native recovery choices are the qualified scope. The separate Native
handoff target-change failure, Windows live qualification, production deployment
and installed shared-skill publication are excluded. No private account or
production browser is used by the new regressions.

Accepted findings: Standards 1 resolved, Spec 0. Highest unresolved severity: none.
