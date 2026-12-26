# Coordinate application authentication in Agent Browser

Agents currently have to assemble application, provider and credential workflows.
Agent Browser owns the journeys it runs across applications, including
progress, recovery and application verification. An embedded ASBA service
owns its application’s journeys independently. Credential services retain custody and their own
approval decisions under existing contracts, including ADR 0004.

## Reuse across applications

Share reusable authentication abstractions from ASBA SDK where both
systems benefit. Each service can run without the other. Keep application requirements and access
checks in SiteGuides, institutional policy with its application, and reusable
identity-provider behavior with each provider. For example, Google can
establish identity while Canva determines which workspace is open.

Expose one discoverable agent-browser-auth trunk with specialized guides for
Google, Microsoft, passwords, passkeys, MFA, recovery and provider development.

Amended 2026-12-26 for CochranResearchGroup/auth-receipts#755: Auth Receipts now
keeps the shared sign-in instructions. The agent-browser-auth skills keep their
names, point to the matching Auth Receipts branch, and keep only the browser,
desktop and handoff controls that Agent Browser owns.

## Concurrent requests and recovery

Under ADR 0009, compatible requests on a shared profile join one journey.
One owner advances it. Each requester verifies its own application access
before continuing. Preserve unrelated work and serialize foreground input.

Complete authorized steps autonomously. Diagnose missing integrations and
unfamiliar hosts without relaxing origin checks. Distinguish automation
failure, credential rejection and access denial. Preserve mandatory approval,
presence and enrollment requirements. Ask for unresolved identity choices
and resume the original journey after intervention.

## Qualification

Apply ADR 0013 to each capability. Require working adapters, provider-free
tests, integration checks and explicitly authorized live acceptance before
advertising operational support. Show unsupported capabilities explicitly.
The decision records the intended design and grants no live access.
