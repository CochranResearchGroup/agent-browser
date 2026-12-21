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
CLI profiles. See gcloud-mcp revision 115af07, `workflows/reconnect.md`.
