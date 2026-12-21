---
name: agent-browser-auth-credentials
description: Choose an authorized password or passkey route and recover failed discovery.
disable-model-invocation: true
---

# Choose the credential source

Follow the service's configured order for the exact account and receiving
origin. Check for an existing authorized session and pending attempt first.
Use a supported private receiver. Never print a password, read a vault,
export browser state, or ask the operator to paste a secret into chat.

## Browser-saved password

Use the original profile on a viewable desktop. Confirm native desktop
readiness, exact window, tab, current origin and focused field. Use the
installed Agent Browser `native_ready` procedure and `browser_control`
status to verify input ownership. Viewer access alone cannot authorize input.
Serialize foreground actions with other tasks. A DOM snapshot cannot establish
the contents of a browser-owned chooser.

Open the saved-login chooser from the verified sign-in field. Confirm the
site and exact account in the native surface before selecting the matching
entry. Never reveal the password or inspect the filled value. If user presence
or OS verification is mandatory, preserve the chooser for the operator.
After selection observe whether the site already submitted. Submit once only
when the form is still waiting and the authorized helper confirms no prior
submission. Verify the destination account independently.

## LastPass extension

Check the installed extension and its unlocked state separately from site
access. An extension account can differ from the website account. Use the
deployment's authorized unlock workflow. Never infer readiness from icon
color, a screen coordinate or the first matching row.

- **Password:** use the verified site field and matching LastPass account
  entry. Keep the username and password paired. Resolve duplicates before
  fill. Check for automatic submission before taking another action.
- **Passkey:** check the website's offered method and expected relying party.
  Verify the native chooser, extension, account and active input owner. Use
  the registered passkey only. Preserve required human presence. A waiting
  callback is not evidence of a phone prompt or failure.
- For an ASBA with the route installed, read `asba-lastpass` from the
  deployment's skill store and use its existing `login_step` or registered
  `lastpass_step`. These are application operations, not generic Browser tools.

## Application-local credentials

If the owning ASBA has a configured local credential adapter, let its normal
login operation use the enrolled account privately. Check method availability
against the current offer and exact target, then retain its attempt ID.
Do not retrieve local files into agent context, combine records, create a
new enrollment, or move the credential to Auth Receipts. Continue through the
same service on an MFA step. See ASBA SDK revision fb8c145,
`src/asba_sdk/auth_methods.py` and `src/asba_sdk/login.py`.

## Auth Receipts

Read the installed `auth-receipts` skill and its login orchestration guide.
Use Agent Browser's `references/authentication.md`, **Recover a login**.

1. On `auth_unavailable`, check the enrolled caller, service health and
   `auth_capabilities`. Recover the supported route and retry safe reads.
   Keep any original request. A transport error does not prove rejection.
2. If exact-host discovery misses, search by service and intended account.
   When the saved and receiving origins differ or multiple candidates match,
   use `prepare_credential_login` with the application's verified sign-in
   destination, original task ID, account hint and request context. Keep the
   saved origin unchanged. Require approval for the exact mapping.
3. Apply only through the authorized private receiver. Inspect and reconcile
   the original request when delivery is uncertain. Never submit a second time
   to obtain a cleaner receipt. Verify application access separately and
   reconcile a failed completion report under its existing idempotency key.

For an operator handoff, use the task's ready native Remote View link. Keep
the same browser and verify return of control before continuing.
