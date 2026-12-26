---
name: agent-browser-auth-credentials
description: Choose an authorized password or passkey route and recover failed discovery.
disable-model-invocation: true
---

# Passwords and passkeys

Run `auth-receipts guide NAME`, or read `auth-receipts://guides/NAME` through MCP.
Keep the same browser task.

| Where the login is | NAME |
| --- | --- |
| Saved in this browser profile | `sign-in/saved-password` |
| LastPass extension, password or passkey | `sign-in/lastpass` |
| Auth Receipts, or you do not know | `sign-in/auth-password` |
| Another passkey or security key | `sign-in/passkey` |
| Auth Receipts reports `auth_unavailable`, or a result is unclear | `sign-in/recover` |

If an application-specific agent (ASBA) runs the sign-in, use its normal login
operation and its own `asba-lastpass` skill.

## If the guide is missing

If `auth-receipts` is not found, prints its usage text instead of a guide, or has
no **Sign in to a site** section, Auth Receipts is missing or out of date on this
machine. Say so in your report. The repair is to install the current Auth Receipts
release with its agent skill. Until then, read the same file in an up-to-date Auth
Receipts checkout, under `skills/auth-receipts/`. If you have no checkout, continue
with Agent Browser's own controls. Do not use an older copy of this skill.

Saved-login lists and passkey windows are outside the page. Use the desktop input
steps in the `agent-browser-auth` skill, including `native_ready`.
