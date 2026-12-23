---
name: agent-browser-auth-mfa
description: Coordinate an enrolled second factor by app, local TOTP, email or SMS.
disable-model-invocation: true
---

# Continue a second factor

Use the original sign-in and currently enrolled factor. Identify the account,
issuer, masked destination, challenge and whether delivery already occurred.
Resolve the destination from authorized service metadata before asking a
person. Preserve the task, challenge and send time. No permission to enroll a
factor, reset an account or change trust settings follows from sign-in.

If Auth Receipts owns the attempt, prefer `assist_authentication` on its
original request and managed task. Resume the existing assistance ID. If an
ASBA owns the challenge, continue through that deployment's private adapter.
Never run two receivers for the same challenge. Keep code and link contents
inside the authorized private channel, including during diagnostics.

## Authenticator and local TOTP

Use only a qualified, enrolled account-bound generator. Read the deployment's
`asba-totp` guide and check actual support before selecting it. An SDK class or
fixture alone is insufficient. The helper must verify account, challenge,
origin, input owner and a sufficient validity window using StableTime and its
uncertainty. Wait for a fresh window before input when needed. Keep seeds and
values inside the generator and private receiver. Preserve a pending attempt
across rollover. Do not try another value after an uncertain submission.

For a provider push, confirm the intended account and sign-in context.
If the owner must approve on a device, explain that specific action and wait
on the existing challenge. Never approve a surprise prompt or trigger a
second push because a callback is slow.

## Microsoft Authenticator number matching

For every fresh prompt, verify the Microsoft origin, intended account and
operator-requested sign-in in the same task. Immediately send the displayed
number and the sign-in purpose to the operator in the same private chat.
Do this without waiting for a request. Ask the operator to approve only that
sign-in on their device. Never relay one-time codes from an app, email or SMS.

## Email

Resolve one authorized mailbox for the displayed destination. Avoid a
circular dependency if that mailbox itself requires the pending login.

| Available route | Check before requesting delivery |
| --- | --- |
| Mail Receipts | Read `mail-receipts-workbench`. Confirm the connected account, address coverage and freshness. Prefer the installed private authentication receiver. |
| Google Workspace | Read `google-workspace-orchestrator`. Confirm the selected Gmail account and existing read grant. Inspect `gws gmail users messages --help` for installed support. |
| Outlook or Microsoft 365 | Confirm the selected Graph account and mailbox. Inspect `msgcli mail --help`. Use the catchall skill only for its assigned mailbox. |

The CLIs can read mail but do not by themselves establish private factor
delivery. Use them only behind an approved private consumer. Match recipient,
expected issuer and challenge window. Distinguish a code from a sign-in link.
For a link, retain the authorized receiving task and verify the expected
destination. Never dump a mailbox or print the link. If a message was already
sent, resolve that delivery first. Hold conflicting or stale matches.

## SMS

Read the installed `im-receipts-mcp` skill and its `references/mfa.md`.
Use IM Receipts' service-owned paired account. Check the intended line,
sender and challenge window. For a new delivery, arm the bounded
`urgent_auth_watch_create` watch and confirm `urgent_auth_watch_status`
reports fresh `live_armed` readiness before requesting one text. Use the
service's fence and sealed consumer workflow. For an existing delivery,
inspect the original watch and challenge before considering a resend.
Cancel unfinished watches and verify restoration of the prior capture mode.

## Finish

Verify the original browser target and account again before private delivery.
Reconcile an uncertain action without replay. Confirm the requested app and
workspace with an authorized read. Record only the route, stage, outcome and
safe evidence reference. A received message alone does not prove login.
