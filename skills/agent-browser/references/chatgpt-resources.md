# Discover named ChatGPT resources

Use this procedure to list accessible custom GPTs or Projects in a specific
ChatGPT workspace and resolve a named resource to a stable reference.

1. Resolve the intended account and workspace through
   [identity routing](family-identity.md). Use the existing dedicated task tab
   and confirm its signed-in account and selected workspace with the
   [ChatGPT SiteGuide](chatgpt.md). Stop if either identity is ambiguous or
   if the selected workspace differs from the request.
2. Inspect the resource type in the verified workspace. For custom GPTs,
   use the workspace's GPT listing. For Projects, use its Projects listing.
   Keep browsing to the relevant visible metadata. A result from another
   workspace or an account-wide listing needs independent evidence of access
   in this workspace before it can be offered.
3. Check the exact displayed name and capture the owner-provided stable
   resource ID or canonical route. Check all available results before
   declaring a name unique. If the same name identifies multiple accessible
   resources of the requested type, present the candidates within this
   workspace and require a confirmed reference. If access or scope cannot be
   verified, withhold the candidate. A partial listing leaves completeness
   unresolved.
4. If authorized to invoke a GPT, open the confirmed GPT in the dedicated tab
   and verify the stable reference and workspace again. Start a fresh
   conversation there. For an independently authorized submission, follow the
   SiteGuide's submit-once and original-conversation readback checks. Verify
   the displayed GPT identity and the fresh conversation reference before
   crediting the outcome. Preserve peer tabs, conversations, and workspace
   settings. If dispatch is uncertain, reconcile the original attempt before
   any retry. For Project discovery, stop at the requested listing or
   resolution.

Keep account, workspace, resource and conversation references in the operator's
private records. Record how the workspace was confirmed, whether the listing
was complete, the selected stable reference when authorized, and the observed
readback and limitations. Omit inaccessible candidates and their locators.

## Exercise the synthetic catalog

From the Agent Browser skill directory, pass the selected synthetic identity
and exact resource title to the bundled inspector.

```sh
node scripts/discover-family.mjs \
  --catalog templates/chatgpt.synthetic.json \
  --extension templates/chatgpt-resources.synthetic.json \
  -- 'Find a named custom GPT in ChatGPT' \
  | node scripts/inspect-chatgpt-resources.mjs chatgpt.sample-team 'Sample Reviewer'
```

Use `chatgpt.sample-personal` to resolve the same title in the other
synthetic workspace. Use `Twin Reviewer` with `chatgpt.sample-team` to see
the accessible candidates for an ambiguous name, then supply
`fixture:chatgpt-gpts/team-twin-reviewer-b` after the title to exercise a
confirmed selection. To list Projects, use `List Projects in ChatGPT` and
pass only the identity to the inspector. The listing excludes records the
fixture marks inaccessible and records from the other workspace.

The inspector reads bundled observations and reports synthetic evidence.
Installed workspace listing and a fresh conversation in an approved GPT
remain open acceptance items.
