# Export and install a portable automation family

Use the skill's portable family helper to transfer reusable discovery and
procedure definitions. Run these commands from the installed skill directory
with Node.js. A bundle and an installed catalog are plain JSON data.

## Prepare and export

Review the selected catalog's names, aliases, constraints and IDs, and review
the definition descriptions for sharing. Keep personal names, workspace names,
account-specific labels, private URLs and other private material out of those
fields. The exporter projects approved field types and removes private record
classes and authority locators. It cannot identify private information embedded
in an otherwise reusable string.

```bash
node scripts/portable-family.mjs export \
  --catalog templates/automation-family.synthetic.json --family design \
  --definitions templates/portable-family.synthetic.json \
  --output /absolute/path/design-family.bundle.json
```

Pass each catalog layer used by discovery with a repeatable `--extension`.
The export carries the selected family, its member applications and their
capabilities, and referenced methods and guides. An application in several
families carries its membership in the selected family. Export references such
as `portable:guides/poster-search` identify bundle records rather than the
sender's configured providers or file locations.

Use the synthetic definitions file as the format example. Each definition
has an ID, kind, target ID and ordered description of the steps or requirements.
A guide targets a guide ID, a routine or playbook targets a capability ID,
a qualification check targets a capability ID, and an integration requirement
targets a method ID. Include a guide description for each selected guide, a
qualification check for each capability, and integration requirements for
each method. Supply the reusable routines and playbooks that apply. These
descriptions let a recipient review or recreate a procedure with its owner.
Installation reads data only. It accepts no executable modules, attachments,
commands as structured actions, or paths to additional bundle files.

## Install and discover

```bash
node scripts/portable-family.mjs install \
  --bundle /absolute/path/design-family.bundle.json \
  --output /absolute/path/design-family.catalog.json
node scripts/discover-family.mjs \
  --catalog /absolute/path/design-family.catalog.json \
  -- 'Find a design in Poster Studio'
```

To install alongside existing workflows, give `install` the recipient's
`--catalog` and all its `--extension` layers. Use the resulting file as an
additional `--extension` in discovery. The helper checks catalog scope,
relationships, IDs and overlapping application names or aliases before
publishing a new file. Existing destination files are preserved. Use the
same recipient layers during installation and discovery.

An installed `portableDefinitions` array holds the descriptions. Find a guide
description by matching the discovery guide ID to its definition's
`targetId`; use capability and method IDs to find the other descriptions.

## Bind and qualify locally

An installed catalog begins with empty identity links, identities and
readiness. Maintain a private local copy of the catalog or extension to add the
recipient identity records, profile references and applicable capability
`identityIds`. Keep resources, settings and credentials in their local owner
systems. Run [identity routing](family-identity.md) to verify the intended
identity and workspace, then work through the applicable integration
requirements and [method constraints](family-method.md).

Run the qualification procedure independently in the recipient environment
with the required authorization and record the observed outcome in the
recipient's readiness records. Exporting, installing and binding all leave
qualification pending. A synthetic bundle stays synthetic and discovery
returns `inspect_fixture`. This example exercises the catalog workflow.
Authorized installed browser results require separate observed evidence.
