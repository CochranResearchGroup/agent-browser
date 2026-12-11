# Responsive browser workspace and one-click teaching

Product lane: PL-BUGFIX

Status: Product decisions confirmed, implementation pending.

A person should be able to see which tabs are open, understand when they will close, launch a browser, or demonstrate a task without leaving the working desktop. After a demonstration, an agent develops the SiteGuide. A later agent should find it from the site and task alone.

## Tab lifetime and the live rail

Apply the [existing tab lifetime contract](0297-2026-10-28-independent-tab-ttl.md). Each tab owns its inactivity countdown. Qualifying activity refreshes that tab. The managed browser closes when its last live tab ends. Handoff-link lifetime, a pending-human hold and disposable profile cleanup have their own lifecycles.

Ordinary launches inherit the configured lifetime for both disposable and saved profiles. Keep open requires an explicit choice. Today the dashboard submits leaveOpen=true, and the [launch handler](../../../cli/src/native/workspace_browser_launch.rs) rejects an omitted or false value before sending true to the owner. Correct both paths. For existing leave-open records, preserve the stored choice until the operator selects **Use normal expiry**, individually or in bulk. Before applying it, identify selected tabs whose existing inactivity would make them eligible to close immediately.

Show a small Lucide tab icon for an observed open tab. Draw a thin bright-green countdown line on each timed tab only. On hover or keyboard focus, show the remaining time and what expires. For perpetual or held tabs, expose the effective reason. A browser row carries no expiry countdown. Draw from the daemon's reported deadline and activity observation. Rendering, hovering, inspecting and refreshing the rail must never count as tab activity.

The live browser and tab inventory drives the rail. Optional session labels and retention details can arrive later. Preserve [immediate desktop selection](0313-2026-12-09-live-rail.md) during delayed inventory, profile or history responses. Add no countdown polling or history scans to the selection path.

Move global actions into the rail header: Open browser, SiteGuides, and workspace status. Place Teach, CDP mode and a tiny Lucide X close to the selected context, with Close available on every session row. Give it the accessible name “Close [session name]”. One click closes that session and preserves sibling sessions. Reclaim the right frame's Agent Browser toolbar height for the viewer.

Summarize healthy and stopped desktops separately, for example “33 ready · 31 stopped”. Use Needs attention for actionable failures, including a requested desktop that failed to start or failed verification. Identify the desktop, failed operation and available recovery. Report an authenticated viewer connection failure separately from native desktop readiness.

Remote View owns its diagnostics and human controls. Move Trace and ID into a Lucide overflow menu as **Start diagnostic trace** and **Copy diagnostics reference**. Indicate an active trace and make its reference available there. Keep human input and the operator's separate automation-input switch directly accessible.

## Open browser and switch build

Show distinct installed browsers immediately using recognizable brand SVGs, including Brave when installed. Group equivalent launcher and executable entries. Put meaningful alternate versions under their browser. Use Lucide SVGs for actions, with accessible names, keyboard access and tooltips. Give names, versions, choices and actions distinct spacing. Put raw compatibility codes, executable details and task IDs in diagnostics.

Populate choices from the last known installed inventory and refresh in the background. Load profiles independently. Show the normal profile and CDP settings alongside the picker. Clicking a browser launches it with those settings. If the executable has disappeared, identify it and refresh its entry. **Custom executable…** opens a file chooser on the host running the browser, starting in likely install locations. Support pasted paths and identify the detected browser and version before launch.

Immediately add one **Opening [browser]…** rail row. Keep the rest of the workspace usable. Repeated selection returns to that operation. Success turns the same row into the live session. On failure show the specific cause and Retry in place. Resolve an uncertain original launch before retrying so one request cannot create duplicate browsers.

Use the Lucide Code2 icon consistently for CDP and express the observed mode in the accessible label. Offer **Relaunch with CDP** or **Relaunch without CDP** for a running browser. Show affected tabs and the risk to unsaved page state before relaunch. Restore selection to the same tab, report observed mode, and preserve the human's automation-input choice.

**Switch build** shows current and selected builds side by side and identifies the actual impact, such as “Relaunch 3 tabs in Chrome 157 using this profile”. If the change risks migrating a saved profile, offer **Test with a copy** and **Use original profile** at that decision. A fresh disposable launch skips migration review.

## Teach once, let an agent develop the guide

The human demonstrates and narrates. Remote View owns recording and audio capture. Agent Browser binds the selected desktop, starting tab and site to a teaching draft, associates the resulting media, and dispatches interpretation. Missing dashboard task metadata should be resolved by the integration. The human needs no task ID, recording ID or file-upload step.

1. **Teach** starts from the selected live tab. Configure the Remote View recorder automatically. On first use default to narration, reuse the selected microphone or system default, and request permission if necessary. Start automatically after approval and active audio capture. Show Starting until capture is confirmed. With permission already granted, one click starts the demonstration.
2. If narration is selected and the mic fails or permission is denied, retain the ready draft. Offer **Retry microphone** or **Record screen only**. Remember the person's explicit choice. Keep the desktop visible with Recording, microphone state, Mute and Stop. Identify the recorded desktop and keep recording across its tabs and popups.
3. **Stop** finalizes the media. Show **Recording saved** only after Remote View confirms it. Attach the video and narration to the draft and queue interpretation automatically. The person can close the dashboard or continue working. Reopening it shows the same job.
4. An agent watches the video, interprets narration in context and develops the procedure over several minutes. Show **Processing**, **Needs your answer**, **Ready for agents**, or **Failed · Retry**. Notify quietly through SiteGuides. Retry interpretation with the saved media. A material ambiguity produces a focused question, for example “Use the newest invoice, or the newest unpaid invoice?” Preserve the rest of the work.
5. Make a completed guide available to agents automatically. For reteaching, keep the working version available during processing and retain the prior revision for recovery. Escalate conflicting instructions the agent cannot resolve. Let the human inspect and correct what was learned. Successful teaching requires no return visit or publication approval.
6. Agents discover guides by site and task. A fresh agent asked to download an invoice should distinguish that procedure from changing a billing contact on the same site. Guide names and IDs are optional for callers.

## Acceptance

| Workflow | Observable result |
| --- | --- |
| Tab expiry | Open two tabs with different finite lifetimes. Act on one, refresh the dashboard, and observe the other's original deadline. Verify physical closure, rail removal, sibling usability and browser exit after the last tab expires. Repeat with explicit keep-open and a restart. |
| Existing retained tabs | Preview a bulk change containing an overdue tab and a recent tab. Verify the preview identifies immediate eligibility, and applying affects only the selection. |
| Slow discovery and launch | Delay profile discovery, select installed Brave, and continue using another desktop. Measure time to first selectable browser separately from time to usable desktop. Verify one pending row, one launch, real viewer input, and actionable failure/retry when the selected build disappears. |
| Switching and closing | Switch CDP mode on a shared browser with automation disabled. Verify the impact notice, selection, actual mode and continued human control. Close one session from the rail and interact with its surviving sibling. |
| Desktop health and diagnostics | Mix ready, intentionally stopped and failed-to-start desktops. Verify only the failure requests attention. Start a diagnostic trace, see active indication and copy its reference without losing access to input controls. |
| Teaching | Test preapproved mic, first permission grant, denied mic and explicit screen-only. Record across a tab change. Stop, leave the dashboard, and verify saved media and continued agent processing. Simulate interpretation failure and retry without rerecording. |
| Agent use and revision | Give a fresh agent only the site and task. Verify retrieval and successful use against a representative task. Reteach with conflicting narration, resolve one focused question, and verify the previous guide stays usable during processing. |

## Evidence to collect during implementation

- In a bounded, read-only sample, join currently live tabs to effective policy, last qualifying activity, deadline, hold reason and physical presence. Distinguish implicit leave-open, genuinely overdue tabs, and stale rail rows. The launch defect is established. Its contribution to the current idle population remains unmeasured.
- Trace the installed-browser catalog, profile load and actual launch separately. A combined catalog request and its timeout do not establish which stage caused the observed delay.
- Verify which Remote View interfaces already support one-action recording setup, mic selection, audio-active confirmation, mute and finalized-media association. Check support for pause/resume before promising omission of sensitive intervals. Route missing recorder capabilities to Remote View. Keep the one-click experience at the Agent Browser boundary.
