# Choose an application execution method

After [family discovery](family-discovery.md), resolve the account and workspace
through their owning system and take the selected identity ID from the match.
Prepare a local assessment for that identity, application, and capability.
Carry explicit requirements from the operator's request into the assessment
before comparing routes. For a browser-only subscription task, set both the
required method kind and the exact subscription experience.

From the Agent Browser skill directory, supply the discovery JSON on stdin.

```sh
node scripts/choose-method.mjs --identity-id team --assessment /absolute/path/assessment.json < /absolute/path/discovery.json
```

The discovery helper can also pipe its match directly into the selector. This
assessment illustrates the bundled synthetic Poster Studio identity and method.

```json
{
  "schemaVersion": 1,
  "evidenceScope": "synthetic",
  "applicationId": "poster-studio",
  "capabilityId": "find-design",
  "identityId": "team",
  "requiredMethodKind": "browser",
  "requiredExperience": "studio-web",
  "methods": [
    {
      "methodId": "poster-browser",
      "experiences": ["studio-web"],
      "availability": "available",
      "access": "allowed",
      "authorization": "allowed",
      "dataBoundary": "allowed",
      "constraints": "satisfied",
      "scores": {
        "reliability": 4,
        "fidelity": 5,
        "cost": 4,
        "time": 3,
        "recoverability": 5
      },
      "ref": "fixture:assessment/poster-browser"
    }
  ]
}
```

Use `local` for assessments of a local discovery match. The scope and all three
IDs must agree with the match and the selected identity. Each method assessment
must refer to one unique method in the match. Use a stable owner-issued locator
for `ref`. Keep the assessment, discovery JSON, and local results in the user's
private scope. Include evidence locators without copying credentials, account
contents, or private task inputs into the assessment.

- `requiredMethodKind` is optional and accepts `browser`, `skill`, `asba`,
  `api`, or `mcp`. Use the optional `requiredMethodId` if the request
  names a specific method. When present, both requirements apply.
- `requiredExperience` is optional and must match one of the method's
  `experiences` exactly. Use a label tied to the actual product surface,
  subscription, and workflow the method supports. A correlated model, feature,
  or output can have a different experience.
- Check method availability and connector access through their owners. Use the
  applicable task authorization and data boundary to assess the method's
  effects and where its inputs and results go. Confirm the capability and
  method constraints, including prerequisites and applicable concurrency rules.
  Only the positive values shown above pass. Omit the assessment entry when
  evidence is missing, or record the unavailable or restricted field.
- Selection requires `tested` or `qualified` readiness for this method and
  identity. The bundled synthetic catalog has `documented` readiness, so the
  example returns `no_eligible_method` with `readiness_unverified`.

Score each dimension from 1 to 5, with 5 most favorable. Higher cost scores mean
lower expected expense. Higher time scores mean faster expected completion.
The selector compares reliability, fidelity, cost, time, and recoverability in
that order, using the first difference. The JSON includes ranked eligible
methods, exclusions with reasons, and available method, readiness and
assessment references. `selectionReason` names the first deciding criterion
against the runner-up or identifies the only eligible route. A tie at the top
returns `ambiguous_method`. Invalid inputs exit with status 2. Other outcomes
exit with status 0 and carry a `status` and `nextAction`.

For `inspect_fixture`, inspect the synthetic decision. For
`verify_authorities`, confirm current availability, workspace, and permissions
through their owners before taking action. The selector reads its two JSON
inputs and emits a recommendation. Selection grants no execution authority,
and synthetic fixtures provide no installed or provider acceptance evidence.
