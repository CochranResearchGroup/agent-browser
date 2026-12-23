# Iowa State access for ILLiad and Scrapaper

Read the installed Microsoft sign-in guide at
`~/.local/share/agent-skills/store/agent-browser-auth-microsoft/current/SKILL.md`
when the requested application leads to an Iowa State sign-in. Keep the
original application task and resume it after the provider returns.

## Scrapaper

For a Scrapaper retrieval, keep its institutional driver and original job.
Read that job on the Scrapaper surface and check the requested document, selected institution and account
evidence. Confirm the verified artifact came from the selected institutional
route before reporting access through that route. Scrapaper’s historical live
qualification covered the institutional publisher route and a verified PDF.
The institutional driver lives in Scrapaper’s `src/scrapaper/isu_signin.py`.

## ILLiad

For an ordinary read of the existing ILLiad Main Menu, use the addressed
browser task and check all three observations.

1. Verify the page origin is exactly `https://iastate.illiad.oclc.org`.
2. With **Profile** already open, verify the patron's visible **Logged in as**
   Net-ID. Compare the full Net-ID joined with `@iastate.edu` to the expected
   account in private configuration. A chooser identity or an email domain
   alone does not verify the patron.
3. Read the signed-in Main Menu at `https://iastate.illiad.oclc.org/illiad/`.
   Confirm the visible **Main Menu** link resolves to
   `illiad.dll?Action=10&Form=10` on that origin. This qualifies a read of the
   Main Menu. For a specified transaction or article, verify that exact
   resource in its owning application.

For software in a checkout, `scripts/verify-isu-illiad.mjs` exports
`readIsuIlliadMainMenu`. Pass the original `serviceTabHandle`, enrolled
service, agent and task names, service base URL and private
`expectedAccount`. The probe uses the existing bounded Service evaluate route.
It returns an outcome and three booleans. Run it against the authorized
ILLiad task after observing the open Profile menu. Keep private inputs and
raw Service responses out of shared logs.

A provider screen, a closed Profile menu or an unreadable target leaves
access pending or unverified. For a hardware prompt or a required approval,
preserve the same task and original attempt. Use the existing native handoff
for the one required human action. On explicit return, verify the same task
and rerun the resource read. Never submit a second sign-in or factor request
to resolve an uncertain outcome.

The Agent Browser probe has local browser fixture coverage. Live Agent Browser
qualification needs a current authorized read of the targeted ILLiad resource.
