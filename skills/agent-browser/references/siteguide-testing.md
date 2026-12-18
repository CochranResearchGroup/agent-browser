# Test a SiteGuide or explore a workflow

Start with one user goal, the authorized environment and account, permitted
effects and a visible success condition. For a QA-only request, report the
findings without changing the guide. For guide development, follow the
project's authoring workflow and [routine guide](playbooks.md). If available,
use `developing-site-guides` for routine design and `asba-teach-siteguide`
for ASBA qualification.

## Map coverage

Discover matching playbooks by site and task with `browser_discover`. Record
the working revision if one exists. Use the existing task and verify the
intended account and organization. Use synthetic data for edge cases.
Choose relevant cases and mark each passed, failed, blocked or untested.

| Case | What to verify |
| --- | --- |
| Ordinary path | Starting state, intended target and independently visible result |
| Empty, loading or full view | Distinguish no results from an unfinished load or pagination |
| Invalid input or denied access | Clear feedback, preserved work and no unintended change |
| Back, refresh or reconnect | Same record, retained edits and no duplicated effect |
| Keyboard or narrow window | Focus, readable controls and a way to recover |

Use isolated fixtures for disruptive cases. Never induce a live failure or
repeat a write merely to produce evidence. If the result is uncertain, stop
and reconcile the original operation. Use the application's private sign-in
path. Withhold sensitive frames and omit credentials, session state, private
data and raw console logs from reports.

## Decide what failed

Check the current page against the expected state and the automation result.
For example, if a search guide expects **Apply** and the page now offers
**Search**, try the equivalent read-only search within scope. Correct results
suggest a stale guide. A reproducible wrong result on the verified account
with a known fixture suggests an application defect. If the browser command
never reached the page, investigate the transport. Record unresolved causes
as unknown.

## Report one finding per issue

- Give the affected goal, environment, revision and starting conditions.
- List minimal safe steps, expected and observed results, frequency and
  workaround. Include only reviewed, sanitized evidence or a private locator.
- Rate impact as critical for data loss or a blocked core journey, high for
  a broken major feature without a workaround, medium for impaired work with
  a workaround, or low for polish. Document uncovered cases separately.

## Qualify a correction

Preserve the working revision. In a [candidate](teaching-review.md), change
the smallest affected step and record its precondition, guarded action,
expected result and retry boundary. Recheck the failed case, ordinary path
and a relevant negative case. Keep the original success criterion. Record
the tested revision, route, evidence and remaining gaps. A passing fixture
alone grants no live execution or publication authority.
