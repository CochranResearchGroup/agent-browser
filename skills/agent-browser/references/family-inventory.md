# Inventory an application before onboarding

Start with a read-only comparison of existing knowledge. Record one observation
per capability, source kind and status in a private worksheet. Keep source
locators, account names, resource identifiers and screenshots there. Never copy
profile data. Discovery gives no authority to launch, submit or retry.

1. Use playbook discovery for the exact site and goal. Compare the returned
   working guides with installed skill references. A missing guide can mean
   incomplete coverage even when an application-specific skill exists.
2. Inspect approved provider catalogs for matching methods, requirements and
   limitations. Record missing or conflicting access separately for each
   workspace. Do not infer authentication from a discoverable method.
3. Review historical implementations, fixtures and failure reports without
   starting retired services. Compare preconditions and expected results.
4. Group repeated observations. Preserve disagreements for investigation and
   identify what a fresh agent still needs to verify. Export only general
   procedures and evidence gaps. Keep candidate procedures out of the working
   guide catalog until qualified.

## ChatGPT inventory

| Source | Reusable knowledge | Remaining evidence |
| --- | --- | --- |
| SiteGuides | Discover by origin and requested task | Earlier discovery returned no working guide. Repeat locally before developing one. |
| Agent Browser skill | Resolve existing profiles, address independent task tabs, inspect uncertain operations | Verify the active workspace and the requested turn before effects. |
| Browser and connector providers | Browser tasks can preserve the requested product experience. A connector can supply a bounded operation. | Verify availability, permissions and product equivalence per method. |
| Parked AuraCall | The historical findings below identify useful checks. | Qualify each check independently on the intended installation. |

### Historical procedures and gaps

Reviewed AuraCall plans at revision 4890a29e70dbd7cf73b303ba6b4fb17d04f347ed.
Plan numbers identify historical evidence only.

- **Model selection** (0278, 0344). Keeping the current model once triggered a
  volatile picker. Leave it closed for that case. For explicit selection,
  verify the resulting model before sending. Stop on a missing control.
- **Completion** (0303, 0304). Tool approval text was mistaken for a final
  answer. Virtualized lists also invalidated position checks. Match a stable
  turn and confirm final assistant content after the tool result.
- **Artifacts** (0344). A normal transfer exit concealed missing files. Check
  expected count, content and turn association. Preserve verified originals
  when another transfer fails.
- **Recovery** (0326). A lost observation outlasted the browser connection.
  Read-only reattachment recovered an answer. Preserve the conversation and
  turn reference and reconcile the original without another Send.
- **Compatibility and failure evidence** (0278, 0304, 0344). Check the pinned
  build and control availability separately. Distinguish a selector timeout
  before submission from incomplete observation after submission. A turn
  match alone did not prove answer fidelity. Verify sibling survival on close.

### Repository fixture

The inventory helper accepts an array of observations for one application and
workspace at a time. Use topics model, completion, artifact, recovery,
compatibility and failure. Source kinds are guide, skill, provider and historical.
Use available, unavailable or conflict for status. Mark conflicting claims from
the same source kind explicitly. Unknown fields and unrecognized observations
are excluded. Available evidence still needs verification.

From the skill directory, pipe a worksheet into `node scripts/inventory.mjs`.
For example, `[{"topic":"completion","source":"guide","status":"unavailable"}]`
reports a missing completion guide. This filter uses the six ChatGPT checks above.

Run the inventory tests from the repository root with
`node --test skills/agent-browser/tests/inventory.test.mjs`.
