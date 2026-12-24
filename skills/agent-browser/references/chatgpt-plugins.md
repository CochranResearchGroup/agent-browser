# Connect or qualify a ChatGPT plugin

If you have no task, [select an existing profile](service-troubleshooting.md#select-an-existing-profile) first.

Verify the [account and workspace](family-identity.md), then open **Plugins → Manage**.
For inventory or connection status, report the visible state and stop.
Before reusing an existing integration, verify its stable app ID, exact endpoint
and account together. Resolve missing or conflicting evidence in the supported
inventory before acting. A shared endpoint can serve several registrations.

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

1. Check that the connected app exposes the intended tool. If it is missing,
   follow openai-connector-install for catalog refresh and recheck the same app.
   With authority for one prompt, choose a harmless read with an independently
   known answer. Withhold the expected values. In a [fresh chat](chatgpt.md),
   preserve existing drafts, select the exact plugin from the @ picker and
   verify its selection survives prompt entry. Request one named tool call
   with exact arguments, limited output and no other actions or retries.
2. Clear overlays before dispatch. Follow [Send once and verify the result](chatgpt.md#send-once-and-verify-the-result)
   for task binding, request ID and submission. After any uncertain Send,
   [reconcile the original turn](chatgpt-recovery.md). A retained draft or a
   prepare request alone cannot settle delivery. Leave suggested follow-ups untouched.
3. Require one matching user turn, terminal completion and a separate readback
   of the full reply in the same conversation. Compare the withheld values
   and inspect activity for the selected plugin and operation. Record client
   observations separately from server invocation evidence. If only the answer
   matches, report that limit. Record untested denial, recovery, media transfer
   and other clients separately in the private acceptance receipt.
