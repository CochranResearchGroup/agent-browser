import type { ServiceManagedWorkspace } from '@agent-browser/client/service-observability';
import { tabDescription } from './tab-description.ts';
import type { NativeRailBrowser, WorkspaceServiceTab } from './service-workspaces.ts';

/** Index current tabs once. Counts and search use the same qualified rows. */
export function buildNativeRailGroups(nodes: readonly NativeRailBrowser[], tabs: readonly WorkspaceServiceTab[], closedTabs: ReadonlySet<string>, query: string) {
  const search = query.trim().toLowerCase();
  const browsers = new Map(nodes.filter(node => node.live && node.browserId).map(node => [node.browserId!, node]));
  const byBrowser = new Map<string, WorkspaceServiceTab[]>();
  let unverifiedTabs = false;
  for (const tab of tabs) {
    if (tab.managedTask && (!tab.presence || tab.presence.state === 'unknown')) unverifiedTabs = true;
    if (!tab.browserId || !browsers.has(tab.browserId) || closedTabs.has(tab.id)
      || tab.lifecycle === 'closed' || tab.lifecycle === 'expired'
      || (tab.managedTask && tab.presence?.state === 'absent')) continue;
    const group = byBrowser.get(tab.browserId) ?? [];
    group.push(tab); byBrowser.set(tab.browserId, group);
  }
  const groups = [...browsers.values()].flatMap(node => {
    const browserTabs = byBrowser.get(node.browserId!) ?? [];
    if (!browserTabs.length) return [];
    const browserMatches = `${node.label} ${node.profileId ?? ''}`.toLowerCase().includes(search);
    const visibleTabs = !search || browserMatches ? browserTabs : browserTabs.filter(tab => `${tabDescription(tab)} ${tab.taskLabel ?? ''} ${/^(?:data|blob|javascript):/i.test(tab.url ?? '') ? '' : tab.url ?? ''}`.toLowerCase().includes(search));
    return visibleTabs.length ? [{ node, browserTabs, visibleTabs }] : [];
  });
  return { groups, browserCount: browsers.size, unverifiedTabs };
}

/** A native target keeps its selected viewer when the daemon later assigns a session. */
export function selectedRailTab(workspace: ServiceManagedWorkspace | undefined, browserId: string | null, tabId: string | null):
  { id: string; targetId: string; browserId: string; sessionId?: string } | null {
  if (!workspace || !browserId || !tabId) return null;
  const key = tabId.replace(/^target:/, '');
  const row = workspace.tabs[key] ?? workspace.observedTabs?.[key];
  if (row) return row.browserId === browserId ? row : null;
  const prefix = `observed:${browserId}:`;
  if (!key.startsWith(prefix)) return null;
  const target = key.slice(prefix.length);
  return Object.values(workspace.tabs).find(tab => tab.browserId === browserId && tab.targetId === target) ?? null;
}

export function railTabSelected(tab: WorkspaceServiceTab, selection: { browserId: string | null; tabId: string | null }) {
  const key = selection.tabId?.replace(/^target:/, '');
  return tab.browserId === selection.browserId && (key === tab.id || key === `observed:${tab.browserId}:${tab.targetId}`);
}
