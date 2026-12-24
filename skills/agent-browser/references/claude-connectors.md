# Claude web connectors

If you have no task, [select an existing profile](service-troubleshooting.md#select-an-existing-profile) first.

SiteGuide candidate v1

Use the existing Agent Browser task for **claude.ai**. For Claude Code or a
desktop configuration, select that client's own procedure. For [family
discovery](family-discovery.md), search by the goals below and keep the
connector name and server URL as separate inputs.

## Verify the destination

Open Claude's account menu. Match the email and active workspace against
the request using [identity routing](family-identity.md). A plan label alone
cannot identify the workspace. Resolve ambiguity before any change.

If signed out, follow [Agent Browser sign-in](../SKILL.md#standalone-authentication).
For **Continue with Google**, retain the Claude opener and select the exact
account in its Google popup. When the popup closes, reselect the original
Claude tab by ID. If browser verification appears, give the page a bounded
wait and check the visible result again. A disappearing puzzle can leave a
browser verification error. Distinguish that error from rejected credentials.
If human input is needed, hand off the same task. Resume by verifying the
Claude account menu, even when the user reports success.

## Inspect connectors

Open **Settings → Plugins → Connectors**. Report the target's visible status
and stop for an inventory request. For an existing connection, match the
stable connector ID, endpoint and account before reuse. Resolve conflicts or
missing evidence before granting access.

## Reconnect an existing connector

Open the verified entry. If connected, proceed to verification. If disabled
in chat, report that setting separately from authorization. For an expired
grant, reconcile any pending operation first. Use the existing entry's
connection action only when authorized and available. If Claude offers only
removal or creation, stop and preserve the entry. Follow the consent and
verification steps below without opening Add.

## Add a custom connector

1. After inventory confirms the requested connection is absent, open the
   sidebar **Plugins → Add → Add custom connector**. Record the authorized
   endpoint, workspace and intended grant owner privately. Enter the exact
   server URL and choose **Continue**.
2. Check the displayed URL again. Replace any generic suggested name with
   the intended name. For automatic OAuth setup, confirm **OAuth Detected**
   and **Automatic registration (DCR)**. If the method differs, reconcile
   the server configuration before Add.
3. Record the request ID before choosing **Add** once. Continue with consent.

## Consent and verification

1. Record a request ID before each sign-in or consent submission.
   Verify the receiving realm, downstream identity, client and requested
   permissions. A stored login can belong to a different principal. Approve
   only the authorized grant through the expected flow.
2. Verify the **Connected** confirmation or connected entry in the same
   account. Cross-check the active grant when server evidence is available.
   In a new chat, inspect **Add files, connectors, and more → Plugins →
   Connectors** for the checked entry. Report a disabled entry separately.
   Stop at connection unless a test prompt is authorized.

If interrupted, inspect the original task operation, owned tabs, connector
inventory and available grant evidence. Registration can precede consent.
Resume the pending step only when identified. Preserve uncertain operations
for reconciliation without repeating Add or consent.

## Qualify a hosted read

1. Select one authorized read with known answers. For a capability list,
   withhold the count and several identifiers at specified positions.
   Verify the connector is enabled and the new composer is empty. Preserve
   existing drafts. Close unrelated onboarding dialogs without changing settings.
2. Name the connector, tool, exact arguments and requested fields. Limit the
   prompt to one call without retries or mutations. Verify the draft, record
   task, tab and request ID privately, then send once. Bind the new user turn
   to its conversation. On interruption, inspect that turn before further input.
3. Expand activity and verify the named connector and operation. Require a
   finished reply with message actions and a separate readback in the same
   conversation. Compare every withheld value. Report any mismatch or missing
   evidence. Record tool search separately from connector calls. A reported
   search can violate a strict single-tool condition even when the read succeeds.
4. Record permission mode and any approval prompt actually observed. Keep
   the hosted result separate from server invocation evidence. A successful
   read leaves catalog coverage, approval isolation, expiry recovery and
   media transfer unverified.
