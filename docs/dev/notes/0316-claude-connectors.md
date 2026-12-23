# Claude web connector coverage, candidate v1

The new [SiteGuide](../../../skills/agent-browser/references/claude-connectors.md)
uses the browser method in the conversation family. It is a written procedure.
The synthetic catalog assigns documented readiness to a sample personal account.
It carries no deployed automation or credentials.

## Prior field observation

On 2026-12-23 the operator completed Claude sign-in after browser verification
failed on the Google return. The agent resumed the original task, verified
the account and added a custom server using automatic OAuth registration.
The server had a registration with zero active grants before consent and
one afterward. Claude showed both connection confirmation and a checked entry.

A fresh hosted chat displayed one Speech Receipts capabilities action.
The finished reply and separate readback matched the local application on
36 families, version 1, operator false and the first, eighteenth and last IDs
(synthesis, sample-sync and live). Claude reported a preliminary tool search.
This supports a hosted read. It cannot establish a strict single-tool run
or an independent server invocation count.

## Candidate checks and limits

Run `node --test skills/agent-browser/tests/claude-connectors.test.mjs` from
the repository root. Check status, new installation, existing-entry recovery
and hosted testing independently. Explicit Code and Desktop requests must
resolve the client before a web procedure can be selected.

The field observation predates this revision. Reconnection, independent
installed discovery, team access, approval isolation, expiry recovery and
media transfer remain unverified. No live effect was repeated for this guide.
