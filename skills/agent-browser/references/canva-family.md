# Find and verify a named Canva design

Use this procedure for a read-only lookup in a specified Canva workspace.
Start with the [family development workflow](developing-automation-families.md)
when this capability is missing from the local catalog.

## Bind the account and workspace

Inventory working SiteGuides through playbook discovery for Canva and the actual
goal. Review the installed `canva-auth-and-readiness` and
`canva-design-discovery` skills for the current canvacli interface. Canva Connect,
hosted Canva MCP, and the browser have separate readiness checks. A registered
browser profile or a successful OAuth check proves only its own surface.

For an authorized Google sign-in, follow [login recovery](authentication.md#recover-a-login).
If the provider has returned to Canva but the original login screen is stale,
check Canva Home in a separate tab on the same task. Never replay the callback.
Use **More account and team options** to verify the account and active team,
then compare the selected design's **Details** with its workspace search result.
A sole team in the account menu and a team offered as a sharing audience
do not establish membership. Require an active workspace marker and the exact
design ID in a listing scoped to that workspace, or an explicit workspace on
the design. If either binding is missing, report which one remains unknown.
Leave sharing settings unchanged.

For local Playwright checks, [Canva observations](../scripts/canva-access.mjs)
separate the original tab or its recorded popup from an unrelated return.
An origin mismatch stops the attempt. A return to Canva only starts the
application check. Neither `sole_team` nor `design_matched` proves membership.

Use [identity routing](family-identity.md) to resolve the intended account
and workspace from operator instructions or existing private bindings.
Confirm both through Canva on the selected route. In an existing authenticated
browser task, inspect the active account and workspace indicators. For Connect,
`canvacli auth verify --json` checks the Connect account. Establish workspace
and design membership using corroborating Canva workspace or workspace-scoped
folder evidence if the Connect response lacks that context. A title, email,
profile label, or account-wide search hit cannot establish workspace membership.
Stop on a missing or mismatched binding before reading the target design.

## Discover, disambiguate and read back

1. Use existing Connect REST via canvacli for metadata when it satisfies the
   request and the intended identity is verified. Use the authorized existing
   browser when it supplies workspace context or the request requires the Canva
   web experience. Use the existing hosted MCP only when the requested read
   needs page or content data and that surface is separately eligible.
2. Search for the supplied title in the verified workspace. The existing
   Connect commands are:

   ```sh
   canvacli workflows search-designs --query "$title" --ownership any --sort-by relevance --json
   canvacli workflows inspect-design --design-id "$design_id" --no-pages --no-content --json
   ```

   Treat search as candidate discovery. Check the exact title and workspace.
   Follow pagination exposed by Canva before declaring a title unique or absent.
   If the workflow returns a partial result without continuation, use the
   existing workspace-scoped browser view or leave the result unresolved.
3. If more than one design still matches, use the operator's confirmed design
   ID or another owner-backed discriminator such as a verified workspace folder.
   Search rank and modification time alone cannot establish intent. Ask for
   clarification if ambiguity remains.
4. Read the chosen design by its stable ID with metadata-only inspection, or
   inspect the selected browser design's metadata and canonical design route.
   Verify the readback ID and title against the selection and confirm the
   workspace evidence still applies. Leave the result unverified if a readback
   conflicts or the route can show the design without proving workspace
   membership. Keep only the necessary evidence in private storage.

This composition uses the existing discovery catalog, Canva account and
workspace authorities, and Canva-owned design reads. The owner procedure is
a versioned skill reference. It can be used without a browser SiteGuide when
the API meets the request. The Connect method represents an API even when
invoked through canvacli. An owner identity can be bound without a browser
profile for that route. Where the common identity helper expects a task and
profile observation, retain API account and workspace evidence from the owner
instead of supplying an invented browser profile or observation. Teach and a
dedicated Agent Browser provider are optional for the family and unnecessary
for this lookup.

## Verify and record coverage

From the Agent Browser skill directory, exercise the synthetic extension:

```sh
node scripts/discover-family.mjs \
  --catalog templates/automation-family.synthetic.json \
  --extension templates/canva-family.synthetic.json \
  -- 'Look up a named design in Canva' \
  | node scripts/inspect-family-fixture.mjs 'Sample Cover'
```

The duplicate in another fixture workspace is excluded. Use `Twin Cover` to
observe a stop on two matches within the same workspace. Supply
`fixture:designs/canva-twin-b` as a second argument when exercising an explicit
confirmed design reference. Use `Stale Cover` to exercise a conflicting
readback. Fixture output carries synthetic evidence and documented catalog
readiness.

For an authorized installed run, use the
[coverage worksheet](../templates/family-coverage-report.md) to record the
observed account and workspace binding, query, candidate ambiguity,
readback ID and title, method and versions, interruptions, and limitations.
Keep private locators and evidence out of the repository. Credentials,
signed URLs, and full workspace dumps do not belong in evidence. Report a
credential rejection, missing workspace proof, ambiguous result, or failed
readback as a distinct gap. Report edit, export, sharing, concurrency, and
recovery as unverified unless separately exercised.
