---
name: agent-browser-auth
description: Sign in to a website with Agent Browser. Route Google and Microsoft SSO, saved passwords, LastPass, local credentials, Auth Receipts and MFA. Resume interrupted logins.
---

# Sign in and verify the destination

Success means the requested application opens with the intended account,
workspace and necessary access. A password receipt or successful SSO page
alone cannot establish that. Read the installed `agent-browser` skill for
task controls and the service's own sign-in instructions for account policy.

## Start or resume

1. Identify the requested application, purpose, account and tenant. Use the
   designated profile. Check existing access with a harmless authorized read
   before initiating a login. A matching email may span multiple workspaces.
2. Prefer an existing application-owned operation. If an ASBA owns it, use
   that deployment's client and original operation ID. Check its readiness,
   current step and input owner. Never attach a second driver. For an ordinary
   browser task use `browser_continue` on its task ID, or `browser_open` once
   when no original exists. Preserve peer tabs and avoid shared account switches.
3. Observe the actual screen and origin. Match the task, browser, profile,
   tab or owned popup, account and relying party to the operation. Choose
   the first authorized, configured method that is both offered and ready.
   If the binding changes, observe again before input. An unexpected redirect
   requires verification through the application's trusted sign-in flow.
4. Keep routine checks quiet. When approval is required, explain the
   application, purpose, initiating task and limits before acting. Preserve
   the original attempt and request ID
   privately. Never expose secrets, seeds, one-time codes, callback URLs or cookies in
   prompts, logs, screenshots or command arguments.

## Microsoft Authenticator number matching

For every fresh prompt, verify the Microsoft origin, intended account and
operator-requested sign-in in the same task. Immediately send the displayed
number and the sign-in purpose to the operator in the same private chat.
Do this without waiting for a request. Ask the operator to approve only that
sign-in on their device. Never relay one-time codes from an app, email or SMS.

## Choose by the current screen

- Google chooser, returning app or CLI reconnect — `~/.local/share/agent-skills/store/agent-browser-auth-google/current/SKILL.md`
- Microsoft account choice, federation or Iowa State — `~/.local/share/agent-skills/store/agent-browser-auth-microsoft/current/SKILL.md`
- Browser passwords, LastPass, local ASBA credentials or Auth Receipts — `~/.local/share/agent-skills/store/agent-browser-auth-credentials/current/SKILL.md`
- Authenticator, TOTP, email or SMS challenge — `~/.local/share/agent-skills/store/agent-browser-auth-mfa/current/SKILL.md`

In a checkout read the matching sibling skill under `skills/`. Follow the
provider guide into the credential or factor guide when that screen appears.
Keep the same request throughout. A federated redirect can change the provider.

## Decide what comes next

| Observation | Action |
| --- | --- |
| Existing signed-in session | Confirm the target account and workspace. Resume only the requested work. |
| Method unavailable before dispatch | Check configuration and provider readiness. Use an eligible alternative only when no effect occurred and policy permits it. |
| A decision or challenge is pending | Follow the original request. For enrolled Auth approval events use the Auth Receipts approval-wakes guide. |
| Input or submission uncertain | Inspect and reconcile the original attempt. Do not switch methods or replay. |
| Credential rejected, permission denied or wrong account | Stop that attempt. Distinguish these outcomes and preserve the browser. |
| Login returns to the app | Verify via a fresh account indicator and an authorized read in the intended workspace. Record application success separately from receiver settlement. |

Ask only for a remaining human action, such as hardware presence, an ambiguous
identity or a required approval. Use the original ready native handoff when
needed. On return, verify control and the same target again. Report the last
verified stage, elapsed time from the original request, outstanding effects
and the next safe action. Keep private references out of shared reports.
