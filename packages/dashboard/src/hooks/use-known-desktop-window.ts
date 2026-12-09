"use client";
import { useEffect, useRef } from "react";
import type { ServiceManagedWorkspace } from "@agent-browser/client/service-observability";
import type { NativeBrowserWindow } from "@/lib/native-window-inventory";

/** Keep an observed route through partial window reads. A pool lifecycle and
 * a native viewing generation are independent. Match the desktop and process,
 * and forget a route as soon as a complete inventory or slot replacement contradicts it. */
export function useKnownDesktopWindow(
  workspace: ServiceManagedWorkspace | undefined,
  browserId: string | null,
  tabId: string | null,
  windows: readonly NativeBrowserWindow[],
  partial: boolean,
) {
  const previous = useRef(new Map<string, NativeBrowserWindow>());
  const browser = browserId ? workspace?.browsers[browserId] : undefined;
  const tab = tabId ? workspace?.tabs[tabId] : undefined;
  const desktop = browser?.desktop;
  const key = browser && desktop && tab?.browserId === browser.id
    ? JSON.stringify([browser.id, browser.pid, desktop.desktop_id, desktop.generation])
    : null;
  const observed = key && desktop ? windows.find(window => window.desktopId === desktop.desktop_id && window.pid === browser?.pid) : undefined;
  const cached = key ? previous.current.get(key) : undefined;
  const replaced = cached && windows.some(window => window.slot === cached.slot &&
    (window.desktopId !== cached.desktopId || window.generation !== cached.generation));
  useEffect(() => {
    for (const [identity, route] of previous.current) {
      if (windows.some(window => window.slot === route.slot && (window.desktopId !== route.desktopId || window.generation !== route.generation))
        || (!partial && !windows.some(window => window.key === route.key && window.pid === route.pid))) {
        previous.current.delete(identity);
      }
    }
    if (key && observed) {
      const routes = previous.current;
      if (!routes.has(key) && routes.size >= 32) routes.delete(routes.keys().next().value!);
      routes.set(key, observed);
    }
  }, [key, observed, partial, windows]);
  return observed || (partial && !replaced ? cached : undefined);
}
