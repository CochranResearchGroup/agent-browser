# Verify one new ChatGPT conversation

For custom GPTs and Projects, start with [workspace resource discovery](chatgpt-resources.md).
The general conversation check below requires a standard chat.
For [interrupted work](chatgpt-recovery.md), resolve the original operation
before considering another submission. For [document critique and generated
files](chatgpt-artifacts.md), confirm the exact authorized attachment and
destination before upload.

Use this SiteGuide for one authorized prompt in the ChatGPT web experience.
The inputs are the intended workspace, requested model or agreed default, prompt,
and expected result. The output is the complete response attributed to its exact
conversation, or a specific unresolved outcome. Send transmits the prompt to
ChatGPT and can consume subscription quota and create conversation history.
Treat Send as an external effect that a closed tab cannot undo.

## Resolve the workspace and prepare a new chat

1. Start with [family discovery](family-discovery.md), [identity routing](family-identity.md),
   and [method selection](family-method.md). Discover current working SiteGuides
   by site and goal through `browser_discover` with category `playbooks`.
   Use the ChatGPT browser route when requested. Keep an unavailable or ambiguous
   identity or model unresolved until it is confirmed.
2. Open or rejoin a dedicated task tab on the verified existing profile using
   ordinary [task navigation](../SKILL.md). Supply the bound profile and mode,
   a stable task key distinct from peers, and the ChatGPT origin
   `https://chatgpt.com/`. Record the returned task, browser, profile and tab
   IDs privately. Confirm the active account and workspace using ChatGPT's
   workspace switcher and [workspace verification](family-identity.md).
   An email can span several workspaces. Stop on a mismatch, an unverified
   workspace or a shared change that could disrupt a peer.

   In the profile menu, expand the current account to read its email and
   workspace without selecting another account. If needed, inspect **Settings**
   and **Account**. A saved login, a profile nickname or a matching Project
   title alone cannot establish which account is active. Keep the operator's
   alias separate from the workspace label shown in ChatGPT.

3. In that tab confirm the ChatGPT origin, the general new-chat view, a blank
   composer, and no previous turns or active generation. Check the private
   task record for a pending or uncertain Send and continue that operation
   with read-only observation if present. For a fresh operation, use the
   ordinary **New chat** control if needed after resolving any existing draft.
   Use a fresh `browser_snapshot` to find the model picker. Select the requested
   available entry, then take a fresh snapshot and verify the resulting model
   display before entering the prompt. If the UI shows only a routing mode such
   as **Auto**, it supports a request for that mode. An exact underlying-model
   request requires evidence of the exact model.

## Send once and verify the result

1. Fill the fresh composer reference with the approved prompt using
   `browser_fill` when supported. Read back the draft and confirm exactly one
   intended Send control is enabled. Use fresh references after page changes.
   Recheck the same workspace and model if either could have changed. If the
   draft, control or task attribution remains unclear, stop before Send.
2. Before Send, retain a private operation record with the original task and tab
   binding, workspace, model, approved prompt locator and one stable Send request
   ID. Mark it pending before dispatch to preserve uncertainty across interruption.
   Use `browser_click` on the verified Send reference once, with that
   `requestId`. Hold exclusive input on that tab through submission. Keep peers'
   tabs intact and coordinate any shared or foreground input through its owner.
3. Read the original tab for the exact prompt as a new user turn. Bind it to the
   conversation route or application conversation ID as soon as it appears.
   Require a unique matching turn and an assistant reply associated with it.
   A click acknowledgment or an empty composer alone cannot establish a sent
   prompt. If Send loses its acknowledgment, use the same read-only checks
   under the original ID, preserving the submitted-or-unknown state until this
   prompt is established. Do not click Send again, press Enter, regenerate,
   navigate to a new chat, or resubmit the original request.
4. Allow a bounded observation period for generation. In the original
   conversation require the absence of generation and interruption indicators
   and positive completion evidence on the matching reply, such as its final
   per-message actions. Treat a network error, rate limit, interrupted response,
   unfinished requested output, or missing terminal evidence as incomplete.
   A quiet page, age of a reply, stable text or disappearance of **Stop** alone
   cannot prove completion. If ChatGPT displays an actual model for that reply,
   check for fallback or mismatch. Report only the model or mode the product
   evidence supports and leave a required exact model unverified when the
   execution label cannot be established.
5. Make a separate read-only observation in the same task, scoping the snapshot
   or supported text read to the matching assistant message. Verify the same
   conversation, exact originating prompt, complete response, and model evidence.
   Require full text or another authorized, complete representation before
   reporting success. A clipped snapshot, changed reply, wrong conversation,
   or playback of an earlier tool result leaves readback unverified.

If interrupted, use the existing same-task continuation and read the original
conversation first. If that binding cannot be observed, preserve the original
operation and report its outcome as unresolved. A visible matched reply can
settle an uncertain Send without another submission. This procedure covers
same-task observation. Exact history recovery after loss of that task requires
its own qualification. See [advanced ChatGPT capabilities](chatgpt-advanced.md)
for the rest of the coverage inventory.

## Exercise and record evidence

From the Agent Browser skill directory, discover the example and run the
synthetic evidence checks:

```sh
node scripts/discover-family.mjs --catalog templates/chatgpt.synthetic.json \
  -- 'Start a new conversation in ChatGPT'
node --test tests/chatgpt-turn.test.mjs
```

The test supplies invented observations to the read-only fixture assessor.
It checks initial workspace and model, original submission even after a lost
acknowledgment, partial and interrupted output, and independent readback.
The catalog reports documented readiness for synthetic identities. The tests
exercise adjudication of supplied evidence and do not observe ChatGPT's live UI.

For an authorized fresh-agent run, use the
[coverage worksheet](../templates/family-coverage-report.md). Keep the exact
task, operation, model, conversation and outcome evidence in private storage.
Use a harmless approved sample with a recognizable completion condition.
Record which workspace and browser task were observed, how the selected
model and originating prompt were verified, whether one Send reached the page,
and whether an independent read recovered the complete response. Record elapsed
time, observed limitations, and any unresolved effects. Keep private prompts,
reply content, conversation URLs and screenshots out of the repository.
