# Bound browser record retention by purpose

Each class of browser record has a retention rule tied to the promise it serves, including archived records. After the documented retry window, Agent Browser may forget a completed operation provided an expired replay cannot repeat the effect and a fresh instruction can still proceed. An expired record's references alone do not justify retaining its dependencies.

Existing installations apply these rules automatically in bounded background batches. Operators can inspect and adjust the policy and see what expired, what remains, and why. Acceptance independently measures selection responsiveness with cleanup idle and storage growth under steady use with cleanup enabled.

## Accepted defaults

- Existing perpetual handoff links retain their validity and the minimum information needed to reopen the target. New durable-profile handoffs remain perpetual by default.
- New disposable handoffs expire seven days after creation by default. Show the expiry at handoff and let the human extend it or keep the link indefinitely. Expiring a link leaves an open browser and its human input alone.
- Retain individual navigation events for seven days and completed tab and session summaries for thirty days by default. Include archived copies in these configurable age and size limits.
- A completed operation has a seven-day retry window by default, measured from the time its outcome becomes known. An uncertain outcome requires reconciliation before that clock can start.

## Uncertain actions, storage pressure and migration

An uncertain outcome belongs to the original action. Check available evidence in the background, retain a compact record if the outcome stays unknown, and keep the browser usable. Only a fresh human instruction can authorize another attempt at an uncertain action. Cleanup never repeats the action.

The retry protocol must distinguish an expired replay from a fresh instruction using bounded state. Preserve duplicate protection for legacy requests until their migration has been verified. Acceptance replays an expired click, then submits the identical click as a fresh instruction. Only the latter executes.

When a diagnostic byte budget fills, evict the oldest eligible diagnostics across active and archived copies. Report the reason and any overage attributable to required handoff or retry information. Human input continues during cleanup and while over budget.

On upgrade, reliably dated records are immediately eligible under their applicable schedules. Undated diagnostics receive one grace period beginning at upgrade. Subsequent restarts preserve that origin. Existing perpetual handoffs retain their validity.

## Reconciliation and diagnostic budget

Once available evidence has been checked, stop polling an unresolved action. Show “Outcome unknown” with the action and its time. New evidence or an operator request can reopen the investigation. The compact record becomes eligible for deletion once the original request can be recognized as expired without it.

The initial shared diagnostic budget is 64 MiB of logical record bytes across navigation details and completed tab and session summaries, including archives. The operator can adjust it. Report reclaimed logical bytes and physical database size separately, and account for valid handoff and retry obligations separately.

## Selection acceptance

Run repeated A → B → A selections against a ready local provider on the same host and optimized build, with both small and production-shaped history. Each workload must have zero pool inventory requests and zero whole-session-document reads attributable to selection, and a p95 below 500 ms from selection to handoff response. Measure click-to-first-visible-frame separately in the authenticated viewer.
