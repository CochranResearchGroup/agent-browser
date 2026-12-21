# Discover an application capability

From the installed Agent Browser skill directory, run the discovery helper with a
local catalog and the requested application and outcome. Node.js 20+ runs the
helper without npm dependencies. This example uses a bundled synthetic catalog.

```sh
node scripts/discover-family.mjs --catalog templates/automation-family.synthetic.json -- 'Find a design in Poster Studio'
```

Read `application`, `capability`, `families`, `identities`, `methods`,
`constraints`, `guides`, `readiness` and `nextAction` from the JSON match.
Use `--stdin` instead of the positional request for private text. The helper
reads only the specified catalog files and returns routing metadata. Keep
catalogs and discovery output containing local identities or private locators
in the user's private scope.

## Locate a local catalog

Use the caller's designated files. For a single user, a conventional location
is `$HOME/.local/state/agent-browser/automation-families/<application-id>/`.
Keep `catalog.json` and `preferences.json` together with owner-only access.
The helpers require explicit paths. For a service or multiple tenants, use
only the assigned directory for the caller. Never fall back to another user's
files or a synthetic identity. If the files are missing, follow the
[onboarding procedure](developing-automation-families.md).

For example, in the installed skill directory, discover the standard ChatGPT
guide and pass the match to [identity routing](family-identity.md).
This example uses `jq` and assumes no explicit identity or project. Include
those inputs in the request when supplied. Inspect the guide and route before
any browser action.

```sh
dir="$HOME/.local/state/agent-browser/automation-families/chatgpt"
match=$(node scripts/discover-family.mjs --catalog "$dir/catalog.json" -- 'Start a new conversation in ChatGPT')
printf '%s\n' "$match" | jq '{status, guides, nextAction}'
printf '%s\n' "$match" | jq -e 'select(.status == "matched") | {discovery: .}' |
  node scripts/route-identity.mjs --settings "$dir/preferences.json"
```


The helper matches whole names or registered alias phrases after normalizing
case and punctuation. Include an application name and a capability phrase.
Clarify multiple application or capability matches. For a known site and task
outside the catalog, use `browser_discover` with category `playbooks`. A local
match with multiple identity options returns `resolve_identity`. Resolve the
account and workspace through their existing authority before choosing a
method. Verify current method availability and applicable permissions through
the linked owner before any action. Preserve explicit method choices.

## Local catalog format

Use a JSON document with `schemaVersion: 1` and `scope: "local"`. The
[bundled example](../templates/automation-family.synthetic.json) uses
`scope: "synthetic"` and invented owner references. Supply a reviewed local
extension with a repeatable `--extension <file>` option. Each extension uses
the same schema and scope as the base, adds distinct IDs and can refer to
records in any supplied layer. Collection ordering does not resolve conflicts.

- `families` declare an `id`, `name` and `ref`.
- `applications` declare an `id`, `name`, `aliases`, one or more
  `familyIds` and a `ref`.
- `capabilities` declare an `id`, `applicationId`, `name`, `aliases`,
  `identityIds`, `methodIds`, `guideIds`, `constraints` and a `ref`. Use
  empty lists where a binding, guide or constraint is absent.
- `identities` declare an `id`, `applicationId`, `label`, `ref` and an
  optional `profileRef` when an owner has bound a browser profile.
- `methods` declare an `id`, `kind` (`browser`, `skill`, `asba`, `api`
  or `mcp`), `constraints` and a `ref`. `guides` declare an `id`, `name`
  and `ref`. Both can use `applicationId` to restrict applicability.
- `readiness` declares a `capabilityId`, `identityId`, `methodId`, `state`
  and evidence `ref`. Supported states are `discovered`, `documented`,
  `tested`, `qualified`, `degraded`, `blocked` and `retired`.
  A missing tuple leaves that combination unverified.

Use local record IDs for joins and stable owner-issued locators for `ref` and
`profileRef`. Keep authoritative profiles, guide contents and evidence in
their owning systems. Duplicate IDs, missing links, cross-application links
to scoped records and mixed fixture/local layers return `invalid_catalog`.
Malformed invocation and catalog errors exit with status 2. Matches, ambiguity
and no-match results exit with status 0 and carry their own `status` field.

`evidenceScope` reflects the supplied catalog. A synthetic match only supports
fixture inspection. A local match carries declared evidence links whose current
state needs owner confirmation. Browser launch, identity verification, method
execution and provider qualification require their own observed workflow.
