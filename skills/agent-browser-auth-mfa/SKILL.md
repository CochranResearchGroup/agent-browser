---
name: agent-browser-auth-mfa
description: Coordinate an enrolled second factor by app, local TOTP, email or SMS.
disable-model-invocation: true
---

# Second factor

Run `auth-receipts guide sign-in/second-factor`, or read
`auth-receipts://guides/sign-in/second-factor` through MCP. It covers TOTP, text
messages, email, phone approval and Microsoft number matching. Continue the same
sign-in and browser task.

## If the guide is missing

If `auth-receipts` is not found, prints its usage text instead of a guide, or has
no **Sign in to a site** section, Auth Receipts is missing or out of date on this
machine. Say so in your report. The repair is to install the current Auth Receipts
release with its agent skill. Until then, read the same file in an up-to-date Auth
Receipts checkout, under `skills/auth-receipts/`. If you have no checkout, continue
with Agent Browser's own controls. Do not use an older copy of this skill.
