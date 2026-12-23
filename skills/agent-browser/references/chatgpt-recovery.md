# Recover an existing ChatGPT response

Start with the private record from the original [ChatGPT turn](chatgpt.md).
Recover the single authorized conversation and response. Resume requires the
original task, profile, tab, identity and workspace, the original Send request
ID, and a locator for the approved prompt. Retain the conversation URL or
application conversation ID as soon as it is observed. Keep these identifiers,
prompt and reply text outside the product repository.

## Reconcile the original Send

1. Inspect the original request with
   `agent-browser --json mcp task-operation TASK REQUEST`. Compare the task,
   tab, profile and action to the private record. Keep the original request
   ID through reconciliation. If the operation supports additional
   reconciliation, use `task-operation TASK REQUEST reconcile` to read new
   evidence for that operation.
2. Use `browser_continue` on the same task to verify its browser, profile, tab
   and current ChatGPT URL. Recheck the original workspace and account when
   their continuity is unclear. Scope observations to the expected prompt and
   its associated assistant turn. Leave other conversations untouched.
3. Distinguish a positive journal result that proves Send never dispatched
   from a missing record or unknown outcome. A retained draft can corroborate
   positive non-dispatch evidence. A draft, empty composer, absent history
   item, timeout or lost acknowledgment cannot settle the effect on its own.
   Record proven non-dispatch and stop recovery. Any fresh Send needs fresh
   authorization. If the original prompt is absent or ambiguous and
   non-dispatch is unproven, record `submission_unknown` and stop when the
   bounded observations are exhausted.
4. A unique, exact user turn in the original conversation establishes the
   submission even if the acknowledgment was lost. Verify the assistant
   response associated with that turn. A click acknowledgment establishes
   delivery at its owner boundary and leaves the application effect for
   page verification. During recovery, preserve the original state and
   leave Send, Enter, regenerate and new chat untouched.

## Verify the exact history entry

Compare the retained conversation URL or ID with its corresponding history
entry, using an exact link or application ID. A title, search hit, timestamp
or similar prompt is insufficient. Treat zero or multiple matches as
unresolved. If the original tab was lost, inspect the original journal and
record that loss. Use an existing authorized inspection context in the same
verified account and workspace if history recovery needs one. Reopening a
verified exact entry requires authority to navigate that inspection context.
Record any replacement task and tab separately and preserve the original
operation attribution. If the stable conversation locator or authorized
context is unavailable, stop with `history_unverified`. Avoid broad history
exports and neighboring conversation reads.

## Verify and attribute the final response

Observe the complete assistant message tied to the exact prompt. Require
positive per-message completion controls and absence of active generation,
interruption or error indicators. Repeat the scoped read independently and
compare conversation, turn identifiers when available, and full reply text.
Leave a changed, clipped, interrupted or still-streaming response unresolved.

In the private report, record identity, verified workspace, original task
and Send ID, conversation locator, turn and readback evidence, completion,
and the evidence scope. Attribute the selected model or mode separately from
an actual reply-model label. State when the actual reply model is unverified.
Include any unresolved effect and the observation that could settle it.
A completed standard response establishes a standard turn. A live Deep
Research report requires separate evidence of the requested research run,
its completion and the resulting report.

## Exercise the fixture

From the Agent Browser skill directory:

```sh
node scripts/discover-family.mjs --catalog templates/chatgpt.synthetic.json \
  --extension templates/chatgpt-resume.synthetic.json \
  -- 'Recover a completed ChatGPT response'
node scripts/chatgpt-recovery.mjs < templates/chatgpt-recovery.synthetic.json
node --test tests/chatgpt-recovery.test.mjs
```

The assessor exercises lost acknowledgments before dispatch and after
submission, exact history lookup, independent report attribution, and
unresolved outcomes. It consumes supplied synthetic observations, returns
a verdict with retry disabled, and performs no browser actions. Use
[the coverage worksheet](../templates/family-coverage-report.md) to report
an authorized installed verification separately, including whether history
was checked in place or recovered after tab loss.
