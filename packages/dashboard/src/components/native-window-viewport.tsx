"use client";
import { NativeDesktopFrame, type NativeWorkspaceApi } from "./native-desktop-frame";
import { reportDashboardComponentFailure } from "@/lib/failure-observation";

import { useEffect, useState } from "react";
import type { NativeBrowserWindow } from "@/lib/native-window-inventory";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";

/** Remote View owns connection, input gating and the generation-bound native
 * window operation. Observing a window creates no managed task or tab custody. */
export function NativeWindowViewport({ target, loading }: { target: NativeBrowserWindow | null; loading: boolean }) {
  if (!target) return <p role="status" className="native-task-message">{loading ? "Checking native browser window…" : "This browser window could not be verified. Refresh browsers to check again."}</p>;
  return <ObservedDesktop key={`${target.desktopId}:${target.generation}:${target.slot}`} target={target} />;
}

function ObservedDesktop({ target }: { target: NativeBrowserWindow }) {
  const [api, setApi] = useState<NativeWorkspaceApi | null>(null);
  const [view, setView] = useState<{ key: string; state: "opening" | "opened" | "failed" } | null>(null);

  const { key, desktopId, windowId, generation } = target;
  useEffect(() => {
    let cancelled = false;
    if (!api) { setView(null); return; }
    setView({ key, state: "opening" });
    void queueWorkspaceFocusRequest(JSON.stringify(["native-desktop", desktopId]), async () => {
      if (cancelled) return;
      try {
        await api.activateWindow(generation, windowId);
        if (!cancelled) setView({ key, state: "opened" });
      } catch (error) {void reportDashboardComponentFailure(error,"native-window-viewport.tsx"); if (!cancelled) setView({ key, state: "failed" }); }
    });
    return () => { cancelled = true; };
  }, [key, desktopId, windowId, generation, api]);
  const current = view?.key === target.key ? view : null;
  return <section className="native-observed-window" aria-label="Native browser window" data-native-window-state={current?.state ?? "opening"}>
    {current?.state === "failed" && <p role="status">The selected window could not be focused. Check the desktop input lock.</p>}
    <NativeDesktopFrame desktopId={target.desktopId} src={`/${target.slot}?workspace=true`} onConnectionChange={setApi} />
  </section>;
}
