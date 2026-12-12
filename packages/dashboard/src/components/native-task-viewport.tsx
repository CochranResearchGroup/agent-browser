"use client";
import {dashboardConfirmationFailure} from "@/lib/response-failure";
import {reportDashboardComponentFailure} from "@/lib/failure-observation";


import { useEffect, useRef, useState } from "react";
import {
  ServiceOperationError, ServiceRequestHttpError,
} from "@agent-browser/client/service-request";
import { NativeDesktopFrame } from "./native-desktop-frame";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";
import { focusConnectedDesktopTab, requestNativeTaskFocus, type NativeTaskFocusTarget } from "@/lib/native-task-focus";

export type NativeTaskViewportTarget = NativeTaskFocusTarget;

type ViewFailure = "handoff" | "operator-access";
type ViewState = { identity: string; desktopIdentity: string; status: "opening" | "opened" | "failed"; url?: string; focusFailed?: boolean; failure?: ViewFailure };

/** Native Remote View supplies the viewer and its authentication. This component
 * opens an observed desktop immediately and resolves unknown routes by handoff.
 * Same-browser, same-desktop tab focus preserves the connected viewer document.
 * Census age does not veto selection. The authenticated service resolves an
 * unknown route for the selected target. Confirmed absence clears the viewer.
 * Failure guidance distinguishes preparation, explicit operator policy and the
 * observable iframe boundary. An unreadable page is not proof of an expired
 * login; Remote View alone owns authentication and connection diagnostics. */
export function NativeTaskViewport({ target, knownWindow, refreshNativeWindows, nativeInventoryIncomplete = false, confirmedAbsentTarget = null, unverifiedTarget = null, hasSelection, desktopUnavailable = false, presenceUnavailable = null, loading = false }: {
  target: NativeTaskViewportTarget | null;
  nativeInventoryIncomplete?: boolean;
  refreshNativeWindows?: (revalidate: boolean) => Promise<void>;
  knownWindow?: { slot: number; generation: number; desktopId: string } | null;
  confirmedAbsentTarget?: NativeTaskViewportTarget | null;
  unverifiedTarget?: NativeTaskViewportTarget | null;
  hasSelection?: boolean;
  desktopUnavailable?: boolean;
  presenceUnavailable?: "absent" | "unknown" | null;
  loading?: boolean;
  onRefresh?: () => Promise<void>;
}) {
  const binding = target ?? unverifiedTarget;
  const canRequest = Boolean(binding);
  const browserId = binding?.browserId;
  const sessionName = binding?.sessionName;
  const targetId = binding?.targetId;
  const displayAllocationId = binding?.displayAllocationId;
  const identity = JSON.stringify([browserId, sessionName, targetId, displayAllocationId]);
  const desktopIdentity = JSON.stringify([browserId, displayAllocationId]);
  const nativeRoute = knownWindow ? JSON.stringify([knownWindow.desktopId, knownWindow.generation, knownWindow.slot]) : null;
  const [attempt, setAttempt] = useState(0);
  const [view, setView] = useState<ViewState | null>(null);
  const mountedUrl = view?.desktopIdentity === desktopIdentity && view.status !== "failed" ? view.url : undefined;
  const generation = useRef(0);
  const resolvedRoutes = useRef(new Map<string, string>());
  const absentIdentity = confirmedAbsentTarget && JSON.stringify([
    confirmedAbsentTarget.browserId, confirmedAbsentTarget.sessionName,
    confirmedAbsentTarget.targetId, confirmedAbsentTarget.displayAllocationId,
  ]);
  useEffect(() => {
    if (absentIdentity) resolvedRoutes.current.delete(absentIdentity);
  }, [absentIdentity]);
  const [rejectedHandoff, setRejectedHandoff] = useState<number | null>(null);
  const requested = useRef<{ identity: string; attempt: number; nativeRoute: string | null } | null>(null);
  useEffect(() => () => {
    generation.current += 1;
    requested.current = null;
  }, []);

  useEffect(() => {
    if (!canRequest || !browserId || !sessionName || !targetId || !displayAllocationId) {
      generation.current += 1;
      requested.current = null;
      setView(null);
      return;
    }
    // Discovery can reveal the viewer URL while a handoff is focusing this tab.
    // Render that URL immediately and let the original selection finish.
    const previous = requested.current;
    if (previous?.identity === identity && previous.attempt === attempt) {
      const recovered = nativeRoute && rejectedHandoff === generation.current;
      if (!recovered && (!previous.nativeRoute || previous.nativeRoute === nativeRoute)) {
        previous.nativeRoute = nativeRoute;
        return;
      }
      resolvedRoutes.current.delete(identity);
    }
    const routeChanged = Boolean(previous?.nativeRoute && previous.nativeRoute !== nativeRoute && nativeRoute);
    const current = ++generation.current;
    requested.current = { identity, attempt, nativeRoute };
    const knownUrl = resolvedRoutes.current.get(identity);
    setView(previous => ({ identity, desktopIdentity, status: "opening",
      url: !routeChanged && previous?.desktopIdentity === desktopIdentity && previous.status !== "failed" ? previous.url ?? knownUrl : knownUrl,
    }));
    void queueWorkspaceFocusRequest(JSON.stringify(["native-desktop", displayAllocationId]), async () => {
      if (generation.current !== current) return;
      try {
        if (nativeRoute || knownUrl || mountedUrl) {
          await focusConnectedDesktopTab({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000), () => generation.current === current);
          if (generation.current === current) setView(previous => previous?.status === "opening" ? { ...previous, status: "opened" } : previous);
          return;
        }
        const pendingHandoff = requestNativeTaskFocus({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000));
        if (nativeInventoryIncomplete) void refreshNativeWindows?.(true);
        const handoff = await pendingHandoff;
        if (generation.current !== current) return;
        if (requested.current?.nativeRoute) {
          setView(previous => previous && { ...previous, status: "opened" });
          return;
        }
        const url = new URL(handoff.handoffUrl, window.location.href);
        if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) {
          throw dashboardConfirmationFailure(handoff,"native_handoff_url_invalid",{source:"packages/dashboard/src/components/native-task-viewport.tsx",owningFunction:"NativeTaskViewport",...{handoffId:handoff.handoffId}});
        }
        // Remember only exact routes visited in this mounted workspace.
        const routes = resolvedRoutes.current;
        if (routes.size >= 32) routes.delete(routes.keys().next().value!);
        routes.set(identity, url.toString());
        // The handoff performs exact authorized focus. Another tab on this
        // desktop does not require navigating the already connected viewer.
        setView(previous => ({ identity, desktopIdentity, status: "opened",
          url: previous?.desktopIdentity === desktopIdentity && previous.url ? previous.url : url.toString(),
        }));
      } catch (error) {void reportDashboardComponentFailure(error,"native-task-viewport.tsx");
        const failure = error instanceof ServiceOperationError || error instanceof ServiceRequestHttpError
          ? error.failure : null;
        const accessCheckRequired = failure?.code === "operator_focus_profile_policy_denied"
          || failure?.code === "operator_focus_authority_required";
        if (generation.current === current && !nativeRoute && !knownUrl && !mountedUrl
            && !accessCheckRequired && error instanceof ServiceRequestHttpError && error.status === 400) {
          setRejectedHandoff(current);
          void refreshNativeWindows?.(true);
        }
        if (generation.current === current) setView(previous => previous?.identity === identity && previous.url
          ? { ...previous, status: "opened", focusFailed: true }
          : { identity, desktopIdentity, status: "failed", failure: accessCheckRequired ? "operator-access" : "handoff" });
      }
    });
  }, [canRequest, browserId, sessionName, targetId, displayAllocationId, identity, desktopIdentity, attempt, unverifiedTarget, nativeRoute, mountedUrl, rejectedHandoff, refreshNativeWindows, nativeInventoryIncomplete]);

  const current = view && (view.identity === identity || (canRequest && view.desktopIdentity === desktopIdentity && view.status !== "failed")) ? view : null;
  const hasBinding = Boolean(binding);
  const selectionMissing = !hasBinding && hasSelection === true;
  return <section className="native-task-viewport" aria-label="Native desktop" data-native-task-failure={current?.status === "failed" ? current.failure : undefined} data-native-task-state={selectionMissing ? loading ? "refreshing" : desktopUnavailable || presenceUnavailable ? "unavailable" : "missing" : current?.status ?? "unselected"}>
    {knownWindow && !hasBinding && <p role="status">Exact tab focus is unavailable for this desktop.</p>}
    {(current?.focusFailed || (knownWindow && current?.status === "failed")) && <p role="status">The selected tab could not be focused.</p>}
    {current?.url ? <NativeDesktopFrame key={desktopIdentity + current.url} src={current.url} desktopId={displayAllocationId ?? undefined} handoffUrl={current.url} />
      : knownWindow ? <NativeDesktopFrame key={nativeRoute} desktopId={knownWindow.desktopId} src={`/${knownWindow.slot}?workspace=true`} />
      : !hasBinding ? selectionMissing ? <div role={loading ? "status" : "alert"} className="native-task-message">
      <p>{loading ? "Refreshing selected tab…" : presenceUnavailable === "absent"
        ? "This task is not currently available. Its retained record does not represent a live browser tab."
        : presenceUnavailable === "unknown"
          ? "This task could not be verified as live. Refresh browsers to check again."
          : desktopUnavailable
        ? "This browser has no native desktop to display. Refresh browsers to check availability, or continue through the workflow that owns this task."
        : "The selected tab cannot be shown. Refresh browsers or select another tab."}</p>
    </div> : <p className="native-task-message">Select a tab to open its native desktop.</p>
      : current?.status === "failed" ? <div role="alert" className="native-task-message">
        <p>{current.failure === "operator-access"
          ? "Check dashboard and profile access before retrying this selection, or choose another tab."
          : "Could not resolve this task's Remote View desktop. Reconnect to retry the selected task."}</p>
        <button type="button" onClick={() => setAttempt(value => value + 1)}>Reconnect to desktop</button>
      </div>
        : <p role="status" className="native-task-message">Connecting…</p>}
  </section>;
}
