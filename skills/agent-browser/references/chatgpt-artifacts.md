# Critique a document and retrieve a ChatGPT artifact

Use this SiteGuide for one approved sample, one critique request, and one
generated file. Upload gives the workspace the sample, Send can consume quota
and create history, and download creates a local copy. Start with an approved
sample, workspace, prompt, output format and content checks, and a private
destination. For a qualification run, the [Garden 17 sample](../templates/chatgpt-artifact-sample.txt)
provides harmless text. A plain-text critique should identify Garden 17 and
explain the missing watering schedule and ownership. The sample can be used
with the provider once the live test is authorized.

## Verify workspace and attachment

1. Use [family discovery](family-discovery.md), [identity routing](family-identity.md),
   and [method selection](family-method.md). Find the ChatGPT SiteGuide by goal,
   then open or rejoin the dedicated task tab on the intended existing profile.
   Verify the account and workspace in the application's workspace switcher.
   Preserve task, profile, browser and tab identifiers privately. Stop at
   a mismatch or an ambiguous workspace. An email can identify multiple
   workspaces.
2. In the verified tab, confirm the origin and an empty new conversation and
   composer. Record the approved source's local path, unique name, size and
   digest privately. Confirm the intended file input from a fresh observation.
   For a Service-owned tab, use the upload-only
   [file-transfer recipe](cli-and-service.md#handling-authentication) with its
   explicit path allowlist and one-file cap. Persist the original upload intent
   and task binding before dispatch. Retain the operation or trace reference
   when the tool supplies one. Supply only this file once.
3. Independently inspect the original composer for exactly one ready attachment
   and zero upload errors. Match its unique name and available size or preview
   to the approved source using the observed selection and app readback. A
   successful file-input call proves file selection only. A pending indicator,
   duplicate, mismatch, or weak correlation leaves the attachment unresolved.
4. After a lost acknowledgment, inspect the original trace if available and
   read the same composer or already-created conversation. Continue when the
   expected attachment is independently attributed. Preserve the uncertain
   upload and stop before Send if the original effect remains unresolved.
   Avoid selecting the file again, opening a new chat, and clearing the
   composer during reconciliation.

## Submit once and retrieve the exact completed output

1. Follow the [single ChatGPT turn procedure](chatgpt.md) for draft readback,
   a stable Send intent, and one dispatch. This time confirm the verified
   attachment stays in the draft. Bind the original prompt and attachment
   together to their unique submitted user turn and exact conversation.
2. Verify a completed assistant reply to that turn. Require terminal evidence,
   then locate the requested downloadable file in that reply and record its
   scoped link or artifact reference privately. If the result is still
   generating, interrupted, missing the file, or ambiguous, leave the critique
   unresolved and observe the original turn. A similarly titled file in
   another message or conversation cannot satisfy this request.
3. Choose a new private destination and record the download intent, original
   conversation, source artifact, and destination before the single click.
   Use the retained tab's [download action](cli-and-service.md#retained-workflow-transport)
   or the appropriate download-only file-transfer recipe. Keep expected type,
   name, and size bounds with the intent. Preserve peer downloads.
4. After a lost acknowledgment, check the recorded original operation where
   supported, the original browser's Downloads, and the intended destination.
   Identify one completed transfer from the original artifact and confirm its
   destination and available size. A missing delivery, partial file, or
   competing copy remains unresolved. This qualification procedure uses one
   download attempt so the original can be attributed without creating a
   second copy. Ordinary download retries follow the existing
   [download procedure](cli-and-service.md#retained-workflow-transport).
5. Independently open the delivered file locally with a reader appropriate for
   the approved type. Confirm it is readable, complete, and discusses the
   approved sample against the agreed checks. A filename, tool result or
   browser completion marker alone provides no content evidence. Report an
   incomplete or wrong artifact without starting another upload or Send.

## Exercise and record the evidence

From the skill directory, run the synthetic discovery and evidence checks:

```sh
node scripts/discover-family.mjs --catalog templates/chatgpt.synthetic.json \
  --extension templates/chatgpt-artifacts.synthetic.json \
  -- 'Critique a document in ChatGPT'
node --test tests/chatgpt-artifacts.test.mjs
```

The assessor checks invented observations, including a byte-length check
and specific content from a supplied synthetic file read. It emits a redacted
status and recovery step. The fixture's composer and conversation references
model attribution an operator must establish in the installed app. UI digest
availability, transfer event correlation, and browser behavior still need
authorized installed evidence. Keep this capability at documented readiness
until the corresponding live observations are recorded.

For authorized qualification, record method and guide revision, verified
workspace and task, one intent per effect, acknowledgment loss and its
readback, content checks, outcome, elapsed time and limitations using the
[coverage worksheet](../templates/family-coverage-report.md). Retain private
operation references and approved files in the task's local storage. Share
redacted statuses and limitations without private paths, conversation links,
prompts, file contents or screenshots.
