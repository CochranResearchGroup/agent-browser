import type { ServiceManagedWorkspace } from "@agent-browser/client/service-observability";
import {dashboardLocalFailure} from "./response-failure.ts";
export type NativeBrowserWindow = {
  key: string;
  desktopId: string;
  slot: number;
  generation: number;
  displayName: string;
  application: string | null;
  windowId: number;
  pid: number | null;
  title: string;
  class: string;
  sessionLabel?: string;
  observedAtMs?: number;
  lastKnown?: boolean;
};

/** Native windows describe viewing availability, never managed tab custody. */
export function nativeBrowserWindows(value: unknown) {
  const source = value as Record<string, unknown> | null;
  if (!source || source.schemaVersion !== 1 || source.source !== "remote-view-native-windows"
    || !Array.isArray(source.desktops) || typeof source.observationAgeMs !== "number"
    || !Number.isFinite(source.observationAgeMs) || source.observationAgeMs < 0
    || typeof source.observedAtMs !== "number" || !Number.isSafeInteger(source.observedAtMs) || source.observedAtMs < 0 || !Number.isFinite(new Date(source.observedAtMs).valueOf())
    || typeof source.unverifiedDesktopCount !== "number" || !Number.isSafeInteger(source.unverifiedDesktopCount)
    || source.unverifiedDesktopCount < 0) throw dashboardLocalFailure(new Error("native_inventory_invalid"),"native_inventory_invalid","packages/dashboard/src/lib/native-window-inventory.ts","nativeBrowserWindows");
  const windows: NativeBrowserWindow[] = [];
  const seen = new Set<string>();
  const observedDesktops = new Set<string>();
  const observedSlots = new Set<number>();
  for (const desktop of source.desktops) {
    if (!desktop || typeof desktop.desktopId !== "string" || !/^[a-f0-9-]{36}$/i.test(desktop.desktopId)
      || !Number.isSafeInteger(desktop.slot) || desktop.slot <= 0
      || !Number.isSafeInteger(desktop.generation) || desktop.generation <= 0
      || typeof desktop.displayName !== "string" || !Array.isArray(desktop.windows)) throw dashboardLocalFailure(new Error("native_inventory_invalid"),"native_inventory_invalid","packages/dashboard/src/lib/native-window-inventory.ts","nativeBrowserWindows");
    observedDesktops.add(desktop.desktopId);
    observedSlots.add(desktop.slot);
    for (const window of desktop.windows) {
      if (!window || !Number.isSafeInteger(window.id) || window.id <= 0 || typeof window.title !== "string"
        || typeof window.class !== "string" || (window.pid !== null && (!Number.isSafeInteger(window.pid) || window.pid <= 0))) throw dashboardLocalFailure(new Error("native_inventory_invalid"),"native_inventory_invalid","packages/dashboard/src/lib/native-window-inventory.ts","nativeBrowserWindows");
      const key = `${desktop.desktopId}:${desktop.generation}:${window.id}`;
      if (seen.has(key)) throw dashboardLocalFailure(new Error("native_inventory_duplicate"),"native_inventory_duplicate","packages/dashboard/src/lib/native-window-inventory.ts","nativeBrowserWindows");
      seen.add(key);
      windows.push({ key, desktopId: desktop.desktopId, slot: desktop.slot, generation: desktop.generation,
        displayName: desktop.displayName, application: typeof desktop.application === "string" ? desktop.application : null,
        windowId: window.id, pid: window.pid, observedAtMs: source.observedAtMs, title: window.title.trim() || window.class || "Browser window", class: window.class });
    }
  }
  return { windows, observedDesktops, observedSlots, ageMs: source.observationAgeMs, observedAtMs: source.observedAtMs, unverified: source.unverifiedDesktopCount };
}

/** A returned desktop is authoritative for its windows, including an empty list.
 * The provider reports a count for unchecked desktops but may omit their identities. */
export function mergeNativeBrowserWindows(previous: NativeBrowserWindow[], snapshot: ReturnType<typeof nativeBrowserWindows>) {
  if (snapshot.unverified === 0) return snapshot.windows;
  const unchecked = previous.filter(window =>
    !snapshot.observedDesktops.has(window.desktopId) && !snapshot.observedSlots.has(window.slot));
  return [...snapshot.windows, ...markNativeWindowsLastKnown(unchecked)];
}

export function markNativeWindowsLastKnown(windows: NativeBrowserWindow[]) {
  return windows.every(window => window.lastKnown) ? windows : windows.map(window => ({ ...window, lastKnown: true }));
}

/** Deduplicate only a matching desktop and process with an actual managed tab.
 * A selected native window keeps its original identity as owner labels arrive. */
export function nativeWindowRows(windows: readonly NativeBrowserWindow[], selected: string | null,
  workspace: ServiceManagedWorkspace | undefined, current: boolean): NativeBrowserWindow[] {
  if (!current || !workspace) return [...windows];
  const sessionsByBrowser = new Map<string, Set<string>>();
  for (const tab of Object.values(workspace.tabs)) {
    if (tab.presence?.state === "absent") continue;
    const labels = sessionsByBrowser.get(tab.browserId) ?? new Set<string>();
    const session = workspace.sessions[tab.sessionId];
    if (session?.browserId === tab.browserId && session.name) labels.add(session.name);
    sessionsByBrowser.set(tab.browserId, labels);
  }
  for (const tab of Object.values(workspace.observedTabs ?? {})) {
    if (!sessionsByBrowser.has(tab.browserId)) sessionsByBrowser.set(tab.browserId, new Set());
  }
  const owners = new Map<string, Set<string>>();
  for (const browser of Object.values(workspace.browsers)) {
    const labels = sessionsByBrowser.get(browser.id);
    if (browser.desktop && browser.presence?.state === "live" && labels) {
      owners.set(`${browser.desktop.desktop_id}:${browser.pid}`, labels);
    }
  }
  return windows.flatMap(window => {
    const labels = owners.get(`${window.desktopId}:${window.pid}`);
    if (!labels) return [window];
    if (window.key !== selected) return [];
    return [{ ...window, sessionLabel: labels.size === 1 ? [...labels][0] : undefined }];
  });
}
