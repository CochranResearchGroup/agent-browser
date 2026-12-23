---
name: agent-browser-auth-microsoft
description: Sign in through Microsoft, including Iowa State work or school accounts.
disable-model-invocation: true
---

# Microsoft sign-in

Confirm the destination tenant, application and intended account before
opening the chooser. Retain the original browser task and application return.
Read the credentials and MFA guides from `agent-browser-auth` as needed.

1. Check the actual Microsoft sign-in or configured institutional federation
   origin. Select the intended account. A single address can have both a
   personal and a **Work or school account** identity. Use the tenant binding.
   If that binding is missing, resolve it before continuing.
2. Follow the offered authorized method. A browser or OS security-key dialog
   belongs to the desktop. Confirm desktop ownership and relying party before
   acting. Preserve mandatory hardware and user-verification challenges.
3. For federation, recheck the new identity provider before any private input.
   Respect conditional access, device registration, consent and stay-signed-in
   policy. Do not change enrollment, persistence or trust settings to proceed.
4. Return to the requesting application. Verify the tenant and signed-in
   principal there. For Outlook, check the intended mailbox, including any
   distinction between the signed-in user and a delegated mailbox.

## Microsoft Authenticator number matching

For every fresh prompt, verify the Microsoft origin, intended account and
operator-requested sign-in in the same task. Immediately send the displayed
number and the sign-in purpose to the operator in the same private chat.
Do this without waiting for a request. Ask the operator to approve only that
sign-in on their device. Never relay one-time codes from an app, email or SMS.

Read the number from the active browser prompt. If it changes, tell the
operator the previous number is obsolete and send the new one after checking
the prompt again. If unreadable, use the existing native handoff. Never guess,
send a screenshot, log the number or trigger another push to get a number.
Wait for the operator and verify the return in the requesting application.

## Microsoft Authenticator after a sign-in timeout

If Microsoft shows **Request wasn't sent** after a long pause, suspect
that the sign-in timed out even if the account and method picker still
look valid. This happened on the Iowa State flow. The message alone
does not establish that Authenticator is unavailable.

1. Recheck the original task for a return to the requesting application.
   If access is already restored, verify the account and resource there.
2. **Next** sends another request. Do not click it or switch factors while
   delivery is uncertain. Check for a matching pending approval in
   Authenticator. If one is active, continue that challenge only.
3. Once the old attempt has expired or ended and no approval is pending,
   restart sign-in from the requesting application in the same task.
   Do not reload the stale Microsoft challenge. Recheck the tenant, account
   and origin before using the enrolled method on the fresh sign-in.

## Iowa State example

Use Agent Browser's `references/authentication.md`, section **Iowa State
Outlook sign-in**, for the Outlook sequence. For a Scrapaper retrieval, keep
its institutional driver and original job. Read that job on the Scrapaper
surface and check the requested document, selected institution and account
evidence. Confirm the verified artifact came from the selected institutional
route before reporting access through that route.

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

Scrapaper's historical live qualification covered the institutional publisher
route and a verified PDF. The Agent Browser probe has local browser fixture
coverage. Live Agent Browser qualification needs a current authorized read of
the targeted ILLiad resource.

When a password route is authorized and an optional native key prompt blocks
it, cancel only the verified dialog once and reobserve. Browser Back does
not dismiss that dialog. Choose **Work or school account** for the institutional
Net-ID. On the method chooser use **Use my password** if offered and permitted.
For an enrolled SMS route, check **Show more verification methods** and match
the masked destination before selecting **Text**. If **Enter code** is already
visible, follow the existing challenge. Do not send a second message.

Reference behavior comes from Scrapaper's `src/scrapaper/isu_signin.py`
and the existing Outlook guide. Other tenants may require different factors.
