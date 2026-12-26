---
name: agent-browser-auth-microsoft
description: Sign in through Microsoft, including Iowa State work or school accounts.
disable-model-invocation: true
---

# Microsoft sign-in

Run `auth-receipts guide sign-in/microsoft`, or read
`auth-receipts://guides/sign-in/microsoft` through MCP. It covers account type,
institution pages, Iowa State and "Request wasn't sent". Number matching is in
`sign-in/second-factor`. Keep the same browser task.

## If the guide is missing

If `auth-receipts` is not found, prints its usage text instead of a guide, or has
no **Sign in to a site** section, Auth Receipts is missing or out of date on this
machine. Say so in your report. The repair is to install the current Auth Receipts
release with its agent skill. Until then, read the same file in an up-to-date Auth
Receipts checkout, under `skills/auth-receipts/`. If you have no checkout, continue
with Agent Browser's own controls. Do not use an older copy of this skill.

## Steps that stay with Agent Browser

- **Iowa State Outlook:** `references/authentication.md` in the `agent-browser`
  skill, section **Iowa State Outlook sign-in**.
- **ILLiad and Scrapaper:**
  `~/.local/share/agent-skills/store/agent-browser/current/references/isu-institutional-access.md`.
- **Task, desktop and handoff controls:** the `agent-browser-auth` skill.
