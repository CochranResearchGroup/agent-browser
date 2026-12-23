import type { ServiceManagedWorkspace } from '@agent-browser/client/service-observability';
import type { WorkspaceServiceBrowser, WorkspaceServiceSession, WorkspaceServiceTab } from './service-workspaces.ts';

/** A failed poll must not keep a previous live observation indefinitely. */
function currentPresence(workspace?: ServiceManagedWorkspace): boolean {
  const age = Date.now() - (workspace?.observedAtMs ?? Number.NaN);
  return Number.isFinite(age) && age >= 0 && age <= 30_000;
}

function tabPresence(workspace: ServiceManagedWorkspace, tab: ServiceManagedWorkspace['tabs'][string], current = currentPresence(workspace), activeIds?: ReadonlySet<string>): 'live' | 'absent' | 'unknown' {
  if (!current) return 'unknown';
  const browser = workspace.browsers[tab.browserId];
  const session = workspace.sessions[tab.sessionId];
  if (!browser || !session || session.browserId !== browser.id || session.profileId !== browser.profileId
    || !(activeIds ? activeIds.has(session.id) : browser.activeSessionIds.includes(session.id))) return 'unknown';
  if (browser.presence?.state === 'absent' || tab.presence?.state === 'absent') return 'absent';
  return browser.presence?.state === 'live' && tab.presence?.state === 'live' ? 'live' : 'unknown';
}

/** Select an exact current task for authoritative handoff verification. Unknown
 * descriptive presence need not wait for another census poll: handoff preparation
 * checks live ownership and focus before returning a ready viewer. Stale, absent
 * and mismatched records cannot acquire a peer's stream. */
export function managedWorkspaceViewport(workspace: ServiceManagedWorkspace | undefined, browserId: string | null, tabId: string | null, selectedStreamAvailable: boolean, current = currentPresence(workspace)) {
  const browser = browserId ? workspace?.browsers[browserId] : null;
  const tab = tabId ? workspace?.tabs[tabId.replace(/^target:/, '')] : null;
  const session = tab ? workspace?.sessions[tab.sessionId] : null;
  const knownTab = Boolean(browser && tab && session
    && tab.browserId === browser.id && session.browserId === browser.id
    && session.profileId === browser.profileId && browser.activeSessionIds.includes(session.id));
  const presence = workspace && tab ? tabPresence(workspace, tab, current) : 'unknown';
  const presenceUnavailable = Boolean(browser && knownTab && presence !== 'live');
  const binding = knownTab && browser?.desktop && tab && session
    ? { browserId: browser.id, sessionName: session.name, targetId: tab.targetId, displayAllocationId: browser.desktop.desktop_id }
    : null;
  const target = current && presence !== 'absent' ? binding : null;
  // Keep the exact selected identity when observation ages. The viewer may
  // resolve its current route; inspector permissions still use current evidence.
  const unverifiedTarget = !current ? binding : null;
  const desktopUnavailable = Boolean(!presenceUnavailable && browser && !browser.desktop && tab?.browserId === browser.id && session?.browserId === browser.id && !selectedStreamAvailable);
  return { target, unverifiedTarget, confirmedAbsentTarget: current && presence === 'absent' ? binding : null, desktopUnavailable, presenceUnavailable: presenceUnavailable && presence !== 'live' ? presence : null, useNativeViewport: Boolean((browser && (browser.desktop || presenceUnavailable || !selectedStreamAvailable)) || (!browserId && !tabId)) };
}

type DashboardManagedTab = ServiceManagedWorkspace['tabs'][string] & { lastSeenAtMs?: number };
type ObservedTab = NonNullable<ServiceManagedWorkspace['observedTabs']>[string] & { lastSeenAtMs?: number };
type DashboardManagedWorkspace = Omit<ServiceManagedWorkspace, 'tabs' | 'observedTabs'> & {
  tabs: Record<string, DashboardManagedTab>; observedTabs?: Record<string, ObservedTab>;
};

/** Keep the last display observation for exactly the same target and process.
 * Each owner snapshot still decides which tab records exist. */
export function retainObservedTabLabels(previous: DashboardManagedWorkspace | undefined, current: DashboardManagedWorkspace): DashboardManagedWorkspace {
  const tabs: Record<string, DashboardManagedTab> = {};
  for (const [id, tab] of Object.entries(current.tabs)) {
    const previousTab = previous?.tabs[id];
    const browser = current.browsers[tab.browserId];
    const previousBrowser = previous?.browsers[tab.browserId];
    if (tab.presence?.state === 'live' && browser?.presence?.state === 'live') {
      tabs[id] = { ...tab, lastSeenAtMs: current.observedAtMs };
    } else if (tab.presence?.state !== 'absent' && browser?.presence?.state !== 'absent' && previousTab
      && previousTab.targetId === tab.targetId && previousTab.browserId === tab.browserId
      && browser && previousBrowser?.pid === browser.pid && previousBrowser.profileId === browser.profileId
      && previousBrowser.desktop?.desktop_id === browser.desktop?.desktop_id
      && previousBrowser.desktop?.generation === browser.desktop?.generation) {
      tabs[id] = { ...tab, title: tab.title ?? previousTab.title, url: tab.url ?? previousTab.url,
        lastSeenAtMs: previousTab.lastSeenAtMs,
        presence: previousTab.presence?.state === 'absent' ? previousTab.presence : tab.presence };
    } else {
      tabs[id] = tab;
    }
  }
  const observedTabs: Record<string, ObservedTab> = {};
  for (const [id, tab] of Object.entries(current.observedTabs ?? {})) {
    observedTabs[id] = { ...tab, lastSeenAtMs: current.observedAtMs };
  }
  const managedTargets = new Set(Object.values(tabs).map(tab => `observed:${tab.browserId}:${tab.targetId}`));
  for (const [id, tab] of Object.entries(previous?.observedTabs ?? {})) {
    const browser = current.browsers[tab.browserId];
    const previousBrowser = previous?.browsers[tab.browserId];
    if (!observedTabs[id] && !managedTargets.has(id) && browser && browser.state !== 'sleeping'
      && browser.presence?.state === 'unknown' && browser.pid === previousBrowser?.pid
      && browser.profileId === previousBrowser.profileId && browser.desktop?.desktop_id === previousBrowser.desktop?.desktop_id
      && browser.desktop?.generation === previousBrowser.desktop?.generation) observedTabs[id] = tab;
  }
  return { ...current, tabs, observedTabs };
}

/** Adapt the public owner snapshot without inventing viewer or child authority. */
export function managedWorkspaceSources(workspace?: DashboardManagedWorkspace, current = currentPresence(workspace)): {
  browsers: WorkspaceServiceBrowser[]; sessions: WorkspaceServiceSession[]; tabs: WorkspaceServiceTab[];
} {
  if (!workspace || workspace.schemaVersion !== 'agent-browser.managed-workspace.v1' || workspace.source !== 'managed-owner') {
    return { browsers: [], sessions: [], tabs: [] };
  }
  const text = (value: unknown): string | null => typeof value === 'string' && value.trim() ? value : null;
  const tabsBySession = new Map<string, ServiceManagedWorkspace['tabs'][string][]>();
  for (const tab of Object.values(workspace.tabs)) {
    const group = tabsBySession.get(tab.sessionId) ?? [];
    group.push(tab); tabsBySession.set(tab.sessionId, group);
  }
  return {
    browsers: Object.values(workspace.browsers).map(browser => ({
      id: browser.id, profileId: browser.profileId, pid: browser.pid,
      browserMode: current && browser.browserMode?.browserId === browser.id
        && browser.browserMode.profileId === browser.profileId && browser.browserMode.pid === browser.pid
        ? browser.browserMode : null,
      displayAllocationId: browser.desktop?.desktop_id ?? null,
      displayName: workspace.profiles?.[browser.profileId]?.name ?? browser.profileId,
      activeSessionIds: browser.activeSessionIds,
      health: browser.state === 'sleeping' || browser.presence?.state === 'absent' ? 'not_started' : current && browser.presence?.state === 'live' ? 'reported' : 'unknown',
      // No operatorVisibleProof or controllable stream follows from inventory.
    })),
    sessions: Object.values(workspace.sessions).map(session => {
      const tabs = tabsBySession.get(session.id) ?? [];
      const metadata = tabs.find(tab => tab.taskMetadata)?.taskMetadata;
      return {
        id: session.id, profileId: session.profileId, browserIds: [session.browserId],
        tabIds: tabs.map(tab => tab.id),
        serviceName: text(metadata?.serviceName), agentName: text(metadata?.agentName), taskName: text(metadata?.taskName),
      };
    }),
    tabs: [...Object.values(workspace.tabs).map((tab): WorkspaceServiceTab => {
      // A session adds a label to this owner-published tab. Missing session
      // metadata cannot veto its presence or reverse a reported closure.
      const browser = workspace.browsers[tab.browserId];
      const presence = browser?.state === 'sleeping' || browser?.presence?.state === 'absent' || tab.presence?.state === 'absent'
        ? 'absent' : current && browser?.presence?.state === 'live' && tab.presence?.state === 'live' ? 'live' : 'unknown';
      return {
        managedTask: true,
        lifetime: tab.lifetime,
        id: tab.id, browserId: tab.browserId, targetId: tab.targetId,
        sessionId: tab.sessionId, ownerSessionId: workspace.sessions[tab.sessionId]?.name ?? null,
        presence: { state: presence },
        lastSeenAtMs: presence === 'unknown' ? tab.lastSeenAtMs : undefined,
        lifecycle: presence === 'live' ? 'ready' : presence === 'absent' ? 'expired' : 'unknown', url: tab.url, title: text(tab.title), taskLabel: text(tab.taskMetadata?.taskName),
        taskMetadata: tab.taskMetadata,
        createdAtMs: tab.createdAtMs,
        profileProperties: workspace.profiles?.[workspace.browsers[tab.browserId]?.profileId] ?? null,
        profileId: workspace.browsers[tab.browserId]?.profileId ?? null,
        desktopId: workspace.browsers[tab.browserId]?.desktop?.desktop_id ?? null,
        inventoryState: workspace.browsers[tab.browserId]?.state ?? null,
      };
    }), ...Object.values(workspace.observedTabs ?? {}).map((tab): WorkspaceServiceTab => ({
      managedTask: false, id: tab.id, browserId: tab.browserId, targetId: tab.targetId, title: tab.title, url: tab.url,
      profileId: workspace.browsers[tab.browserId]?.profileId, desktopId: workspace.browsers[tab.browserId]?.desktop?.desktop_id,
      lastSeenAtMs: !current || workspace.browsers[tab.browserId]?.presence?.state !== 'live' ? tab.lastSeenAtMs : undefined,
    }))],
  };
}
