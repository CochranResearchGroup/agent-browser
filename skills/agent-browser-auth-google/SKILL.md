---
name: agent-browser-auth-google
description: Continue a Google website sign-in or an existing Google CLI connection.
disable-model-invocation: true
---

# Google sign-in

For a website, run `auth-receipts guide sign-in/google`, or read
`auth-receipts://guides/sign-in/google` through MCP. Keep the same browser task.
For the browser's own controls, use the `agent-browser-auth` skill.

## If the guide is missing

If `auth-receipts` is not found, prints its usage text instead of a guide, or has
no **Sign in to a site** section, Auth Receipts is missing or out of date on this
machine. Say so in your report. The repair is to install the current Auth Receipts
release with its agent skill. Until then, read the same file in an up-to-date Auth
Receipts checkout, under `skills/auth-receipts/`. If you have no checkout, continue
with Agent Browser's own controls. Do not use an older copy of this skill.

Google command-line tools are separate. A website sign-in does not sign them in.

## Existing gcloud-mcp job

Follow the deployed `gcloud-mcp` reconnect guide. Keep its original job,
listener, chosen CLI, client, profile, account and project. Use its own
continuation. Distinguish gog, community gws and official gwscli enrollment.
After the return, verify a permitted read through the same CLI and account.
If only the browser succeeded, diagnose the original credential update or
grant before considering another login. Never transfer credentials between
CLI profiles.

### Verify a Cloud project read

For an authorized request to inspect one Cloud project through gcloud, use the
existing gcloud-mcp `start_job` operation with this request shape. Substitute the
intended context before submission and retain the original job ID immediately.
The owner can automatically reconnect an eligible account after an
authentication failure. Before starting the job, confirm that the request
covers that reconnect or that the selected account is ineligible for it.

```json
{
  "request": {
    "cli": "gcloud",
    "account": "agent@example.com",
    "project": "example-project",
    "args": ["projects", "describe", "example-project"]
  }
}
```

An existing original job is the continuation anchor. After interruption call
`inspect_job` for that ID before any continuation. Follow a recorded
`resumed_job` with `inspect_job`. If the owner has a reconnect in progress,
follow it. If no continuation is recorded, use the owner's reconnect workflow
on the original job when authorized. Retain the existing
grant and use the owner's `resume_job` when its reconnect guide directs it.
Reinspect the original after a lost or uncertain reply. Keep the request
incomplete while its outcome is unknown. A browser success page or
`authentication_complete` only advances the reconnect.

A completed read must have exit zero, select the requested CLI, account and
project, and return that exact `projectId`. The account check uses the
router's resolved context and its actual CLI account selector. A matching
project name alone is insufficient. A failed read after a successful return
keeps the operation incomplete. Use the owner's typed status to distinguish
credential rejection or an unavailable connection from a resource denial.

The bundled `scripts/verify-google-cli-read.mjs` checks the direct owner
responses locally. Send one private JSON object on stdin with `expected`
containing `jobId`, `account` and `project`, plus the original
`inspect_job` object under `original`. If that object links a `resumed_job`,
include its direct inspection object under `resumed`. Run it with
`node <absolute-skill-directory>/scripts/verify-google-cli-read.mjs`. The
output contains only verification status and, on failure, a reason. This
check uses the existing owner relationship and issues zero commands to the
CLI or provider. Keep the original private evidence outside the repository.
For tasks on another CLI or resource, verify the original operation through
that CLI's own supported read.
