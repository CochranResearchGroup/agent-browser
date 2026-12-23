"use client";
import {dashboardResponseFailureError,responseFailureMetadata} from "@/lib/response-failure";
import {reportDashboardComponentFailure} from "@/lib/failure-observation";

import { useCallback, useEffect, useRef, useState } from "react";
import { fetchCoordinatedDashboardRead, startCompletionDrivenDashboardPoll } from "@/lib/dashboard-read-coordinator";
import { DASHBOARD_WORKSPACE_SELECTION_EVENT } from "@/lib/workspace-url-selection";
import { markNativeWindowsLastKnown, mergeNativeBrowserWindows, nativeBrowserWindows, type NativeBrowserWindow } from "@/lib/native-window-inventory";

/**
 * Native discovery proceeds independently of managed-task and diagnostic reads.
 * Keep Remote View access failures visible without discarding last observed windows.
 */
export function useNativeBrowserWindows() {
  const [windows, setWindows] = useState<NativeBrowserWindow[]>([]);
  const [loading, setLoading] = useState(true);
  const [issue, setIssue] = useState<string | null>(null);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const flight = useRef<Promise<void> | null>(null);
  const expiry = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mounted = useRef(true);
  const observation = useRef({ token: -1, firstSeen: 0 });
  const refresh = useCallback((revalidate = false): Promise<void> => {
    if (flight.current) return flight.current;
    const request = (async () => {
      let failureIssue = "Could not load Remote View browser windows. Check Remote View sign-in and access, or the service connection, then refresh browsers.";
      try {
        const response = await fetchCoordinatedDashboardRead("/api/v1/desktops/browser-windows?include_hidden=true", { freshForMs: 1000, revalidate });
        failureIssue = "Remote View browser inventory is unavailable. Showing the last observed windows.";
        if (!response.ok) {
          let failureCode = "native_inventory_unavailable";
          if (response.status === 401) {
            failureIssue = "Sign in to Remote View to load browser windows. Your dashboard sign-in does not sign you in to Remote View. After signing in, refresh browsers.";
            failureCode = "native_inventory_sign_in";
          } else if (response.status === 403) {
            failureIssue = "Remote View denied access to browser windows. Check your account permissions before refreshing browsers.";
            failureCode = "native_inventory_forbidden";
          }
          const payload = await response.clone().json().catch(() => ({ success: false }));
          throw dashboardResponseFailureError(payload, failureCode, { source: "packages/dashboard/src/hooks/use-native-browser-windows.ts", owningFunction: "useNativeBrowserWindows" });
        }
        if (response.headers.get("content-type")?.toLowerCase().includes("text/html")) {
          failureIssue = "Remote View returned a web page instead of browser windows. Check Remote View sign-in and access, then refresh browsers.";
          throw new Error("native_inventory_access_page");
        }
        const payload=await response.json();
        if(responseFailureMetadata(payload))throw dashboardResponseFailureError(payload,"native_inventory_unavailable",{source:"packages/dashboard/src/hooks/use-native-browser-windows.ts",owningFunction:"useNativeBrowserWindows"});
        const result = nativeBrowserWindows(payload);
        if (!mounted.current) return;
        const firstSeen = performance.now() - result.ageMs;
        if (observation.current.token !== -1 && observation.current.token !== result.observedAtMs
          && firstSeen < observation.current.firstSeen) return;
        observation.current = { token: result.observedAtMs, firstSeen: observation.current.token === result.observedAtMs ? Math.min(observation.current.firstSeen, firstSeen) : firstSeen };
        const ageMs = performance.now() - observation.current.firstSeen;
        if (ageMs >= 30_000) {
          if (expiry.current) clearTimeout(expiry.current);
          setWindows(previous => markNativeWindowsLastKnown(mergeNativeBrowserWindows(previous, result)));
          setIssue("Remote View browser inventory is stale. Showing the last observed windows.");
          return;
        }
        setWindows(previous => mergeNativeBrowserWindows(previous, result));
        setIssue(result.unverified ? "Some Remote View desktops could not be checked." : null);
        if (expiry.current) clearTimeout(expiry.current);
        expiry.current = setTimeout(() => { setWindows(markNativeWindowsLastKnown); setIssue("Remote View browser inventory is stale. Refresh browsers."); }, 30_000 - ageMs);
      } catch (error) {
        void reportDashboardComponentFailure(error,"use-native-browser-windows.ts");
        if (!mounted.current) return;
        if (expiry.current) {
          clearTimeout(expiry.current);
          expiry.current = null;
        }
        setWindows(markNativeWindowsLastKnown);
        setIssue(failureIssue);
      } finally { if (mounted.current) setLoading(false); flight.current = null; }
    })();
    flight.current = request;
    return request;
  }, []);
  useEffect(() => {
    mounted.current = true;
    const select = () => setSelectedKey(new URL(window.location.href).searchParams.get("native-window"));
    select();
    window.addEventListener("popstate", select);
    window.addEventListener(DASHBOARD_WORKSPACE_SELECTION_EVENT, select);
    const stop = startCompletionDrivenDashboardPoll(() => refresh(), 3000);
    return () => { mounted.current = false; stop(); if (expiry.current) clearTimeout(expiry.current); window.removeEventListener("popstate", select); window.removeEventListener(DASHBOARD_WORKSPACE_SELECTION_EVENT, select); };
  }, [refresh]);
  const select = useCallback((target: NativeBrowserWindow) => {
    const url = new URL(window.location.href);
    url.searchParams.set("native-window", target.key);
    history.replaceState(history.state, "", `${url.pathname}${url.search}${url.hash}`);
    window.dispatchEvent(new PopStateEvent("popstate"));
  }, []);
  return { windows, loading, issue, selectedKey, select, refresh };
}
