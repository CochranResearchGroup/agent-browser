---
name: agent-browser-auth-google
description: Continue a Google website sign-in or an existing Google CLI connection.
disable-model-invocation: true
---

# Google sign-in

Keep the original application task and the selected Google account together.
Use the credentials and MFA guides from `agent-browser-auth` as each step appears.

1. Distinguish a website's **Continue with Google** from an existing CLI
   authorization job. For the website, start at its trusted sign-in control.
   Inspect the owned popup or redirect and verify Google's receiving origin.
   Keep the opener. For a chooser select the exact requested address.
   A remembered row is only a candidate. Stop on an unexplained account change.
2. For a password prompt use the credentials guide. An exact host miss can
   occur when a record is saved for the main Google site. Use cooperative
   discovery against the actual receiving origin. For a passkey or phone
   prompt verify the relying party, account and current challenge. Never
   interpret a waiting callback as proof that a phone prompt was delivered.
3. Check the returning application's name and account. Continue only within
   the authorized sign-in. Stop for unexpected clients, new grants, increased
   scopes or security-setting changes. If Google explicitly reports an expired
   chooser before input, first check for an outstanding operation. Use its
   offered recovery only when the previous attempt is settled.
4. Reobserve the original app. If the callback tab is blank or the opener
   still says **Log in**, check the trusted app home in a separate owned tab
   on the same task. Never reload or reproduce a callback URL. Verify the
   account, workspace and requested read there. A successful website login
   says nothing about a separate API token.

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
