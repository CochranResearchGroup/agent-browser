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

## Iowa State example

Use Agent Browser's `references/authentication.md`, section **Iowa State
Outlook sign-in**, for the qualified Outlook sequence. For Scrapaper use its
own institutional driver and verify access to the requested resource.

When a password route is authorized and an optional native key prompt blocks
it, cancel only the verified dialog once and reobserve. Browser Back does
not dismiss that dialog. Choose **Work or school account** for the institutional
Net-ID. On the method chooser use **Use my password** if offered and permitted.
For an enrolled SMS route, check **Show more verification methods** and match
the masked destination before selecting **Text**. If **Enter code** is already
visible, follow the existing challenge. Do not send a second message.

Reference behavior comes from Scrapaper's `src/scrapaper/isu_signin.py`
and the existing Outlook guide. Other tenants may require different factors.
