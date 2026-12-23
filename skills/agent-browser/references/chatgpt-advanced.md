# Discover advanced ChatGPT capabilities

For **Inspect connectors**, report the visible installation and connection state.
For **Install a plugin** or **Qualify a plugin**, follow [ChatGPT plugins](chatgpt-plugins.md).
If discovery misses a named integration, search by capability and keep the
requested name and endpoint as inputs.

From the Agent Browser skill directory, use the advanced catalog alongside the
ChatGPT base catalog. It reuses the base application's browser route and
synthetic Personal and Team identities.

```sh
node scripts/discover-family.mjs \
  --catalog templates/chatgpt.synthetic.json \
  --extension templates/chatgpt-advanced.synthetic.json \
  -- 'View settings in ChatGPT'
```

Use the [ChatGPT SiteGuide](chatgpt.md) for task and workspace identity. For a
local request, verify the exact signed-in workspace and role before inspecting
availability. One account can hold multiple workspaces with different controls,
permissions and subscriptions. Keep current role, availability and evidence
locators in the private identity's records. Stop for clarification if the
workspace or the named product surface is ambiguous.

## Read availability and qualification

- **Unavailable** uses `blocked` for an exact workspace and route with observed
  denial, an explicit disabled state, or a verified missing prerequisite.
  Record the reason. The sample Personal administration route illustrates a
  missing admin role in the fixture.
- **Untested** has no readiness tuple for the selected workspace and method.
  An unrecognized label or a page that has not loaded leaves availability open.
- **Verified** requires an observed result for the exact workflow, workspace
  and method. The sample Personal Settings route's `tested` state is synthetic.
  The Team fixture carries no Settings evidence.

Discovery returns route candidates. A visible entry establishes only observed
visibility, and fixture results apply only to the named sample context.

## Goals, inputs and evidence

| Goal | Inputs and prerequisite | Output to verify | Effects to authorize |
| --- | --- | --- | --- |
| Run Deep Research | Workspace, approved question, sources and available research mode | Completed report and sources from the original request | Starts a research job, may access authorized sources and use quota |
| Create a site | Intended Sites surface, workspace and approved brief or existing site reference | Exact draft reference and preview, or publication readback if separately authorized | Draft creation or edits can persist. Publishing makes content available to its configured audience |
| Find Dot | Exact label, workspace and intended outcome | Observed entry and product meaning, or a scoped reason the route is unavailable | Inspect visibility only. Resolve the product and effects before invocation |
| Inspect plugins or connectors | Workspace, requested integration and policy context | Displayed integration name and lifecycle state | Listing is read-only. Authorization, data retrieval, external actions and disconnection have separate effects |
| Generate an image | Workspace, approved prompt and any approved input assets | Image in the addressed conversation or verified local artifact | Submits content, can use quota and can persist generated content |
| View settings | Existing task and verified workspace | Settings navigation and the requested section's visible controls | View the section. Setting changes are outside this route |
| Inspect Data controls | Existing task and approved section | Visible control labels for the selected workspace | Reading labels is separate from exports, deletions and preference changes |
| View workspace administration | Confirmed workspace and current admin role | Exact administration section and scoped readback | Preserve membership, billing and workspace policies during read-only inspection |

When Settings shows a Data controls entry, discovery can offer the separate
read-only inspection goal. For an unfamiliar capability, record the observed
label privately and define a goal, inputs, observable result and effect
boundary before adding a reusable workflow.

## Verify a Settings view

1. Continue the existing ChatGPT task and verify its workspace. If Settings is
   already open, use the Settings navigation. Otherwise open the visible
   Settings entry from the profile menu without selecting another workspace.
2. Select the requested section and confirm the corresponding visible panel.
   General can be checked by observing its Appearance control. Read only the
   authorized control names. Preserve the current values.
3. Record the same task, profile, workspace and tab, the section observed, and
   any missing evidence in a private receipt. Hold the claim at the view that
   was observed. If a page action has an uncertain outcome, inspect the original
   action before considering another dispatch.

The catalog lists missing advanced procedures so the agent can report the
gap before attempting any unverified workflow.
