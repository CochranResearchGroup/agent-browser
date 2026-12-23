# Connect or qualify a ChatGPT plugin

Verify the [account and workspace](family-identity.md), then open **Plugins → Manage**.
Match the requested integration by app ID or endpoint where available. Resolve
duplicate names before acting. For inventory only, report the visible state and stop.

Use the openai-connector-install skill for current client requirements, OAuth
setup and acceptance. Keep the workspace, endpoint, grant owner, authorized
scopes and permitted effects together in the private task record. Record each
effect's intent and request ID before dispatch. Resume at the first unverified step.

## Install or reconnect

1. **Choose the route.** Reuse a connected match. For an existing disconnected
   plugin, open its connection flow. For a new custom server, verify the approved
   HTTPS MCP endpoint and OAuth discovery first. Resolve an unavailable Add
   control with the workspace owner before changing developer or admin settings.
2. **Create once.** In **Plugins → Add → Add custom MCP server**, check the
   name, Server URL and OAuth method. Expand **Advanced OAuth settings**.
   Compare issuer, registration method and selected scopes with the approved
   setup. Resolve extra defaults before accepting the trust warning. Scroll
   **Create as a plugin** fully into view and check its center is unobstructed.
   After Create, look for **Continue to [plugin]**, a new task tab or an
   existing entry in Manage. Discovery alone proves only metadata access.
3. **Connect.** Follow Continue to the expected sign-in realm. Verify the
   downstream account even when both fields are autofilled. Use the authorized
   credential pair through private input. A service login binds its own data
   and permissions to this plugin. Check the client and permissions on the
   consent page before approving. Keep callback URLs, codes and cookies private.
4. **Verify.** Check the callback outcome and reopen Manage in the original
   workspace. Confirm the exact connected entry. Where available, corroborate
   it with the server's active grant count for that client and owner. A registered
   client can still have zero grants. Stop here for installation alone.

## Recover an interrupted connection

- **Create acknowledged, form still open.** Inspect the original task operation,
  visible dialog, task tabs, Manage and available registration evidence.
  Continue an existing flow. Treat an unresolved effect as uncertain and follow
  [Agent Browser retry rules](../SKILL.md) before another Create.
- **Consent returns 403.** Keep the registration. Distinguish a rejected login
  from a rejected consent POST. Ask the server owner to check the pending
  request, session binding and Origin validation. A no-referrer policy can
  produce a null Origin on a form POST. Preserve strict origin checks.
  After repair, obtain fresh authorization through the same plugin.
- **Callback returned, connection missing.** Check for an issued code versus
  an exchanged grant and refresh the connected list. Report the last confirmed
  step if they disagree. Preserve the existing client for diagnosis.

## Qualify one hosted read

1. With authority for one prompt, choose a harmless read with an independently
   known answer. Withhold the expected values. In a [fresh chat](chatgpt.md),
   preserve existing drafts, select the exact plugin from the @ picker and
   verify its selection survives prompt entry. Request one named tool call
   with exact arguments, limited output and no other actions or retries.
2. Check the Send target for overlays. If obstructed before dispatch, verify
   focus in the intended composer and the current keyboard submit behavior.
   After any uncertain Send, [reconcile the original turn](chatgpt-recovery.md)
   before further input. A retained draft or a prepare request alone cannot
   settle delivery. Leave any suggested follow-up untouched.
3. Require one matching user turn and its reply. Compare the withheld values
   and inspect activity for the selected plugin and operation. Record client
   observations separately from server invocation evidence. If only the answer
   matches, report that limit. Record untested denial, recovery, media transfer
   and other clients separately in the private acceptance receipt.
