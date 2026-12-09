"use client";
import {dashboardConfirmationFailure} from "@/lib/response-failure";
import {reportDashboardComponentFailure} from "@/lib/failure-observation";


import { useEffect, useRef, useState } from "react";
import {
  ServiceOperationError, ServiceRequestHttpError,
} from "@agent-browser/client/service-request";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";
import { focusConnectedDesktopTab, requestNativeTaskFocus, type NativeTaskFocusTarget } from "@/lib/native-task-focus";

export type NativeTaskViewportTarget = NativeTaskFocusTarget;

type ViewFailure = "handoff" | "operator-access" | "viewer-page" | "viewer-access";
type ViewState = { identity: string; desktopIdentity: string; status: "opening" | "opened" | "failed"; url?: string; focusFailed?: boolean; failure?: ViewFailure };

/** Native Remote View supplies the viewer and its authentication. This component
 * selects the exact owned task and embeds only its ready durable handoff.
 * Same-browser, same-desktop tab focus preserves the connected viewer document.
 * Census age does not veto selection. The authenticated service resolves an
 * unknown route for the selected target. Confirmed absence clears the viewer.
 * Failure guidance distinguishes preparation, explicit operator policy and the
 * observable iframe boundary. An unreadable page is not proof of an expired
 * login; Remote View alone owns authentication and connection diagnostics. */
export function NativeTaskViewport({ target, unverifiedTarget = null, hasSelection, desktopUnavailable = false, presenceUnavailable = null, loading = false, onRefresh }: {
  target: NativeTaskViewportTarget | null;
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
  const [attempt, setAttempt] = useState(0);
  const [view, setView] = useState<ViewState | null>(null);
  const generation = useRef(0);
  const resolvedRoutes = useRef(new Map<string, string>());
  const requested = useRef<{ identity: string; attempt: number } | null>(null);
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
    if (requested.current?.identity === identity && requested.current.attempt === attempt) return;
    const current = ++generation.current;
    requested.current = { identity, attempt };
    const knownUrl = resolvedRoutes.current.get(identity);
    setView(previous => ({ identity, desktopIdentity, status: "opening",
      url: previous?.desktopIdentity === desktopIdentity && previous.status !== "failed" ? previous.url ?? knownUrl : knownUrl,
    }));
    void queueWorkspaceFocusRequest(JSON.stringify(["native-desktop", displayAllocationId]), async () => {
      if (generation.current !== current) return;
      try {
        if (knownUrl) {
          await focusConnectedDesktopTab({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000));
          if (generation.current === current) setView(previous => previous?.status === "opening" ? { ...previous, status: "opened" } : previous);
          return;
        }
        const handoff = await requestNativeTaskFocus({ browserId, sessionName, targetId, displayAllocationId }, AbortSignal.timeout(15000));
        if (generation.current !== current) return;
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
        if (knownUrl) {
          if (generation.current === current) setView(previous => previous?.status === "opening" ? { ...previous, status: "opened", focusFailed: true } : previous);
          return;
        }
        const failure = error instanceof ServiceOperationError || error instanceof ServiceRequestHttpError
          ? error.failure : null;
        const accessCheckRequired = failure?.code === "operator_focus_profile_policy_denied"
          || failure?.code === "operator_focus_authority_required";
        if (generation.current === current) setView({ identity, desktopIdentity, status: "failed", failure: accessCheckRequired ? "operator-access" : "handoff" });
      }
    });
  }, [canRequest, browserId, sessionName, targetId, displayAllocationId, identity, desktopIdentity, attempt, unverifiedTarget]);

  const current = view && (view.identity === identity || (canRequest && view.desktopIdentity === desktopIdentity && view.status !== "failed")) ? view : null;
  const hasBinding = Boolean(binding);
  const selectionMissing = !hasBinding && hasSelection === true;
  return <section className="native-task-viewport" aria-label="Native desktop" data-native-task-failure={current?.status === "failed" ? current.failure : undefined} data-native-task-state={selectionMissing ? loading ? "refreshing" : desktopUnavailable || presenceUnavailable ? "unavailable" : "missing" : current?.status ?? "unselected"}>
    {current?.focusFailed && <p role="status">The selected tab could not be focused.</p>}
    {!hasBinding ? selectionMissing ? <div role={loading ? "status" : "alert"} className="native-task-message">
      <p>{loading ? "Refreshing selected tab…" : presenceUnavailable === "absent"
        ? "This task is not currently available. Its retained record does not represent a live browser tab."
        : presenceUnavailable === "unknown"
          ? "This task could not be verified as live. Refresh browsers to check again."
          : desktopUnavailable
        ? "This browser has no native desktop to display. Refresh browsers to check availability, or continue through the workflow that owns this task."
        : "The selected tab cannot be shown. Refresh browsers or select another tab."}</p>
      {onRefresh && <button type="button" disabled={loading} onClick={() => void onRefresh()}>{loading ? "Refreshing browsers" : "Refresh browsers"}</button>}
    </div> : <p className="native-task-message">Select a tab to open its native desktop.</p>
      : current?.status === "failed" ? <div role="alert" className="native-task-message">
        <p>{current.failure === "operator-access"
          ? "Check dashboard and profile access before retrying this selection, or choose another tab."
          : current.failure === "viewer-access"
            ? "Check Remote View sign-in or access. The embedded page could not be inspected."
            : current.failure === "viewer-page"
              ? "The Remote View desktop page is unavailable. Its handoff was prepared, but a Native viewer page did not load."
              : "Could not prepare this task's Remote View handoff. Refresh the task, then retry this selection."}</p>
        {current.url && <>
          <p>{current.failure === "viewer-access"
            ? "Open Remote View to check access, then retry this selection."
            : "Check Subsystem health or open Remote View, then retry this selection."}</p>
          <a href={current.url} target="_blank" rel="noopener noreferrer">Open Remote View</a>
        </>}
        {onRefresh && <button type="button" disabled={loading} onClick={() => void onRefresh()}>{loading ? "Refreshing browsers" : "Refresh browsers"}</button>}
        <button type="button" disabled={!canRequest} aria-label="Retry native desktop" onClick={() => setAttempt(value => value + 1)}>Retry</button>
      </div>
        : current?.url ? <iframe
          title="Native Remote View desktop" src={current.url} allow="clipboard-read; clipboard-write; fullscreen"
          allowFullScreen referrerPolicy="same-origin"
          onLoad={event => {
            const frame = event.currentTarget;
            if (!frame.isConnected) return;
            let failure: ViewFailure = "viewer-page";
            try {
              if (frame.contentWindow?.location.href === "about:blank") return;
              // Native workspace embedding is same-origin. Check only its page
              // boundary; Remote View owns connection status and frame delivery.
              const body = frame.contentDocument?.body;
              if (!body) failure = "viewer-access";
              if (body?.id === "viewer" && body.dataset.workspace === "true") return;
            } catch (error) {void reportDashboardComponentFailure(error,"native-task-viewport.tsx");
              // Cross-origin redirects and blocked frames are unverified access,
              // not evidence that authentication expired or the desktop ended.
              failure = "viewer-access";
            }
            resolvedRoutes.current.delete(identity);
            setView(previous => previous?.identity === identity && previous.url === frame.src
              ? { ...previous, status: "failed", failure } : previous);
          }}
        /> : <p role="status" className="native-task-message">Opening native desktop…</p>}
  </section>;
}
