"use client";
import { useEffect, useState } from "react";
import { focusConnectedDesktopTab, type NativeTaskFocusTarget } from "@/lib/native-task-focus";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";
import { reportDashboardComponentFailure } from "@/lib/failure-observation";

/** Start the same native viewer as an observed window. Tab focus is independent
 * of the connection and never changes the operator's input settings. */
export function KnownDesktopViewport({ slot, focus }: { slot: number; focus: NativeTaskFocusTarget | null }) {
  const [focusFailure, setFocusFailure] = useState(false);
  const [viewerFailed, setViewerFailed] = useState(false);
  const browserId = focus?.browserId;
  const sessionName = focus?.sessionName;
  const targetId = focus?.targetId;
  const displayAllocationId = focus?.displayAllocationId;
  useEffect(() => {
    let current = true;
    setFocusFailure(false);
    if (browserId && sessionName && targetId && displayAllocationId) {
      void queueWorkspaceFocusRequest(JSON.stringify(["native-desktop", displayAllocationId]), async () => {
        if (!current) return;
        try {
          await focusConnectedDesktopTab({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000));
        } catch (error) {
          void reportDashboardComponentFailure(error, "known-desktop-viewport.tsx");
          if (current) setFocusFailure(true);
        }
      });
    }
    return () => { current = false; };
  }, [browserId, sessionName, targetId, displayAllocationId]);
  return <section className="native-task-viewport" aria-label="Native desktop">
    {focusFailure && <p role="status">The desktop is open. The selected tab could not be focused.</p>}
    {viewerFailed && <p role="alert">The Remote View desktop page could not be loaded.</p>}
    <iframe title="Native Remote View desktop" src={`/${slot}?workspace=true`} allow="clipboard-read; clipboard-write; fullscreen"
      allowFullScreen referrerPolicy="same-origin" onLoad={event => {
        try {
          if (event.currentTarget.contentWindow?.location.href === "about:blank") return;
          const body = event.currentTarget.contentDocument?.body;
          setViewerFailed(body?.id !== "viewer" || body.dataset.workspace !== "true");
        } catch { setViewerFailed(true); }
      }} />
  </section>;
}
