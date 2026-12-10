"use client";
import { useEffect, useState } from "react";
import { NativeDesktopFrame } from "./native-desktop-frame";
import { focusConnectedDesktopTab, type NativeTaskFocusTarget } from "@/lib/native-task-focus";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";
import { reportDashboardComponentFailure } from "@/lib/failure-observation";

/** Start the same native viewer as an observed window. Tab focus is independent
 * of the connection and never changes the operator's input settings. */
export function KnownDesktopViewport({ slot, focus }: { slot: number; focus: NativeTaskFocusTarget | null }) {
  const [focusFailure, setFocusFailure] = useState(false);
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
          await focusConnectedDesktopTab({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000), () => current);
        } catch (error) {
          void reportDashboardComponentFailure(error, "known-desktop-viewport.tsx");
          if (current) setFocusFailure(true);
        }
      });
    }
    return () => { current = false; };
  }, [browserId, sessionName, targetId, displayAllocationId]);
  return <section className="native-task-viewport" aria-label="Native desktop">
    {(focusFailure || !focus) && <p role="status">{focusFailure ? "The selected tab could not be focused." : "Exact tab focus is unavailable for this desktop."}</p>}
    <NativeDesktopFrame key={slot} src={`/${slot}?workspace=true`} />
  </section>;
}
