---
name: agent-browser-auth
description: Sign in to a website with Agent Browser. Route Google and Microsoft SSO, saved passwords, LastPass, local credentials, Auth Receipts and MFA. Resume interrupted logins.
---

# Sign in to a site

Auth Receipts keeps the sign-in instructions for every client. Run
`auth-receipts skill`, or read `auth-receipts://skills/auth-receipts` through MCP,
and follow **Sign in to a site**. The guides for browser methods also work when the
Auth service is down.

That section picks a branch from the screen you see. If you already know the
screen, run `auth-receipts guide NAME` or read `auth-receipts://guides/NAME`.

| What you see | NAME |
| --- | --- |
| Google sign-in or account chooser | `sign-in/google` |
| Microsoft, work or school, or an institution's page | `sign-in/microsoft` |
| A password this browser profile has saved | `sign-in/saved-password` |
| A LastPass password or passkey | `sign-in/lastpass` |
| A password, and you do not know where it is stored | `sign-in/auth-password` |
| Any other passkey or security key | `sign-in/passkey` |
| A code, number, phone approval or email link | `sign-in/second-factor` |
| An interruption, unclear result or wrong account | `sign-in/recover` |

## If the guide is missing

If `auth-receipts` is not found, prints its usage text instead of a guide, or has
no **Sign in to a site** section, Auth Receipts is missing or out of date on this
machine. Say so in your report. The repair is to install the current Auth Receipts
release with its agent skill. Until then, read the same file in an up-to-date Auth
Receipts checkout, under `skills/auth-receipts/`. If you have no checkout, continue
with Agent Browser's own controls. Do not use an older copy of this skill.

## Browser controls for a sign-in

These stay with Agent Browser. The installed `agent-browser` skill has the details.

- **Task:** continue the existing task with `browser_continue`. Use `browser_open`
  once only when no task exists. Keep the other tabs and the profile's current
  account as they are.
- **Desktop input:** a saved-login list, LastPass window or security-key prompt is
  outside the page. Before using one, follow the `native_ready` procedure in
  `references/authentication.md` and check `browser_control`. Seeing the desktop
  does not mean you control it.
- **Handing over to a person:** send the link from `browser_handoff` once it is
  ready. When they finish, check that you have control again and that the page is
  still the right one.
- **Application steps:** `references/authentication.md` has the Iowa State Outlook
  sequence. `references/isu-institutional-access.md` covers ILLiad and Scrapaper.
- **Google command-line tools:** see
  `~/.local/share/agent-skills/store/agent-browser-auth-google/current/SKILL.md`.
