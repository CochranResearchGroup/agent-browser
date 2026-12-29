"use client";
import {dashboardConfirmationFailure,dashboardLocalFailure} from "@/lib/response-failure";
import {reportDashboardComponentFailure} from "@/lib/failure-observation";


import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ChevronDown, LogOut, Monitor, PanelLeftClose, PanelLeftOpen, RefreshCw, Search, Link2, Wrench, Plus, BookOpen, X } from "lucide-react";
import {TimerReset} from 'lucide-react';
import {TabExpiryStatus, NormalExpiryDialog} from './tab-expiry';
import { buildNativeRailGroups, railTabSelected } from "@/lib/native-rail";
import { tabDescription } from "@/lib/tab-description";
import { queueWorkspaceFocusRequest } from "@/lib/workspace-focus-request";
import type { NativeRailBrowser, WorkspaceServiceTab } from "@/lib/service-workspaces";
import { writeDashboardWorkspaceUrlSelection } from "@/lib/workspace-url-selection";
import type { ServiceManagedHandoff } from "@agent-browser/client/service-observability";
import { requestServiceRemoteViewHandoff } from "@agent-browser/client/service-request";
import { SubsystemHealthIndicator } from "@/components/subsystem-health";
import { NativeHandoffDrawer } from "@/components/native-handoff-drawer";
import { TeachDesktop } from "@/components/teach-desktop";
import { BrowserModeButton } from "@/components/browser-mode-button";
import { SanitizerShield } from "@/components/sanitizer-shield";
import { SanitizerSuspensionWarning, useSanitizerSettings } from "@/components/sanitizer-settings";
import { NativeTabActions } from "@/components/native-tab-actions";
import type { NativeBrowserWindow } from "@/lib/native-window-inventory";

import { WorkspaceLaunchRow } from "@/components/workspace-launch-row";
import { useWorkspaceLaunch } from "@/hooks/use-workspace-launch";
import { ManualBrowserLaunchDialog } from "@/components/manual-browser-launch-dialog";
import type { ProfileLabSource } from "@/components/profile-lab";
import { WorkspaceLibraryDialog } from "@/components/workspace-library-dialog";

function LastSeen({ at }: { at?: number }) {
  if (at === undefined) return null;
  const time = new Date(at);
  return Number.isFinite(time.valueOf())
    ? <small>Last seen <time dateTime={time.toISOString()}>{time.toLocaleString()}</time></small> : null;
}

type Props = {
  runtimeEnvironment?: "production" | "development";
  nodes: readonly NativeRailBrowser[];
  handoffs?: readonly ServiceManagedHandoff[];
  loadHandoffs?: () => Promise<readonly ServiceManagedHandoff[]>;
  tabs: readonly WorkspaceServiceTab[];
  selection: { browserId: string | null; tabId: string | null };
  userLabel: string;
  diagnosticsHref?: string;
  onLogout: () => void;
  canEndLocalSession?: boolean;
  onRefresh: () => Promise<void>;
  children: ReactNode;
  loading?: boolean;
  error?: string | null;
  nativeWindows?: readonly NativeBrowserWindow[];
  nativeSelection?: string | null;
  nativeIssue?: string | null;
  onSelectNativeWindow?: (target: NativeBrowserWindow) => void;
};

/** Compact inventory and native viewer share one authoritative source snapshot. */
export function CompactNativeWorkspace({ runtimeEnvironment, nodes, tabs, handoffs, loadHandoffs, selection, userLabel, diagnosticsHref = "/service", onLogout, canEndLocalSession = true, onRefresh, children, loading, error, nativeWindows = [], nativeSelection, nativeIssue, onSelectNativeWindow }: Props) {
  const sanitizerControls = useSanitizerSettings();
  const [launchOpen, setLaunchOpen] = useState(false);
  const [launchNotice, setLaunchNotice] = useState<string | null>(null);
  const [libraryOpen, setLibraryOpen] = useState(false);
  const [labSource, setLabSource] = useState<ProfileLabSource | null>(null);
  const [librarySection, setLibrarySection] = useState<'profiles'|'guides'|'lab'>('profiles');
  const [launchProfile, setLaunchProfile] = useState<string | undefined>();
  const [handoffsOpen, setHandoffsOpen] = useState(false);
  const [sharedLink, setSharedLink] = useState<{ url: string; label: string; expiresAtMs?: number | null } | null>(null);
  const [shareBusy, setShareBusy] = useState(false);
  const sharePending = useRef(false);
  const [shareError, setShareError] = useState<string | null>(null);
  const shareFocus = useRef<HTMLElement | null>(null);
  const shareTab = async (tab: WorkspaceServiceTab, opener: HTMLElement | null) => {
    const { desktopId, targetId, browserId } = tab;
    const sessionName = tab.ownerSessionId || tab.sessionId;
    if (sharePending.current || !tab.managedTask || !desktopId || !targetId || !browserId || !sessionName) return;
    shareFocus.current = opener;
    sharePending.current = true; setShareBusy(true); setShareError(null); setSharedLink(null); setHandoffsOpen(true);
    try {
      // Sharing prepares the same native desktop as selection. Preserve gesture
      // order without spending this request's deadline behind an older focus.
      await queueWorkspaceFocusRequest(JSON.stringify(["native-desktop", desktopId]), async () => {
        const handoff = await requestServiceRemoteViewHandoff({
          includeExpiry: true,
          baseUrl: window.location.origin, signal: AbortSignal.timeout(15000),
          browserId, sessionName,
          displayAllocationId: desktopId, params: { targetId },
          serviceName: "agent-browser-dashboard", agentName: "operator", taskName: "Share browser task", jobTimeoutMs: 10000,
        });
        const url = new URL(handoff.handoffUrl, window.location.origin);
        if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash
            || !/^\/remote-view\/[A-Za-z0-9_-]+$/.test(url.pathname)) throw dashboardConfirmationFailure(handoff,"invalid_handoff_url",{source:"packages/dashboard/src/components/compact-native-workspace.tsx",owningFunction:"shareTab",...{handoffId:handoff.handoffId}});
        setSharedLink({ url: url.toString(), label: tabDescription(tab), expiresAtMs: handoff.handoffExpiresAtMs });
      });
    } catch (error) {void reportDashboardComponentFailure(error,"compact-native-workspace.tsx"); setShareError("Could not prepare this link. Refresh browsers and check access before trying again."); }
    finally { sharePending.current = false; setShareBusy(false); }
  };
  const [collapsed, setCollapsed] = useState(false);
  const [width, setWidth] = useState(224);
  const [query, setQuery] = useState("");
  const [closedGroups, setClosedGroups] = useState<Set<string>>(new Set());
  const drag = useRef<{ x: number; width: number } | null>(null);
  const root = useRef<HTMLElement>(null);
  const [closedTabs, setClosedTabs] = useState<Set<string>>(new Set());
  const closingSessions = useRef(new Set<string>());
  const [closedSessions, setClosedSessions] = useState<Set<string>>(new Set());
  const [expirySelection,setExpirySelection]=useState<string[]|null>(null);
  const liveTabs = useMemo(() => tabs.filter(tab => !tab.sessionId || !closedSessions.has(tab.sessionId)), [tabs, closedSessions]);
  const selectedTask = liveTabs.find(tab => railTabSelected(tab, selection) && tab.managedTask && tab.sessionId && !closedTabs.has(tab.id));
  const sanitizerSelection = selectedTask?.presence?.state === "live" && selectedTask.browserId && selectedTask.id
    ? {
        browserId: selectedTask.browserId,
        tabId: selectedTask.id,
        sessionId: selectedTask.sessionId ?? null,
        targetId: selectedTask.targetId ?? null,
        url: selectedTask.url ?? null,
        title: tabDescription(selectedTask),
        profileId: selectedTask.profileId ?? nodes.find(node => node.browserId === selectedTask.browserId)?.profileId ?? null,
      }
    : null;
  const teachingTab = liveTabs.find(tab => railTabSelected(tab, selection) && !closedTabs.has(tab.id) && tab.presence?.state !== "absent");
  const teachingWindow = nativeWindows.find(item => item.key === nativeSelection && !item.lastKnown);
  const teachingDesktop = teachingTab?.desktopId;
  const teachingSelection = teachingWindow
    ? { tabId: teachingWindow.key, desktopId: teachingWindow.desktopId, windowPid: teachingWindow.pid, slot: teachingWindow.slot, generation: teachingWindow.generation }
    : teachingTab && teachingDesktop ? { tabId: teachingTab.id, desktopId: teachingDesktop, site: teachingTab.url } : null;
  const [closeRefreshError, setCloseRefreshError] = useState<string | null>(null);
  const closeSession = async (tab: WorkspaceServiceTab) => {
    const { sessionId, browserId, ownerSessionId } = tab;
    if (!sessionId || !browserId || closingSessions.current.has(sessionId)) return;
    closingSessions.current.add(sessionId);
    setCloseRefreshError(null);
    try {
      const response = await fetch("/api/dashboard/session-close", {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ sessionId, browserId }), signal: AbortSignal.timeout(15000),
      });
      const reply = await response.json();
      if (!response.ok || reply.success !== true || reply.data?.closed !== true || reply.data?.taskRetained !== false || reply.data?.sessionId !== sessionId || reply.data?.browserId !== browserId) {
        throw dashboardConfirmationFailure(reply, "dashboard_session_close_unconfirmed", { source: "packages/dashboard/src/components/compact-native-workspace.tsx", owningFunction: "closeSession", taskId: sessionId, browserId });
      }
      setClosedSessions(current => new Set(current).add(sessionId));
      setClosedTabs(current => new Set([...current, ...tabs.filter(item => item.sessionId === sessionId).map(item => item.id)]));
      try { await onRefresh(); }
      catch (error) { void reportDashboardComponentFailure(error, "compact-native-workspace.tsx"); setCloseRefreshError("Session closed. Refresh browsers to update inventory."); }
    } catch (error) {
      void reportDashboardComponentFailure(error, "compact-native-workspace.tsx");
      setCloseRefreshError(`Could not confirm closure of ${ownerSessionId || sessionId}. Refresh browsers to check the session.`);
    } finally { closingSessions.current.delete(sessionId); }
  };
  const tabClosed = async (tab: WorkspaceServiceTab) => {
    // Only an exact owner receipt reaches this callback. Hide its stale frame
    // immediately while the authoritative inventory refresh completes.
    setClosedTabs(current => new Set(current).add(tab.id));
    setCloseRefreshError(null);
    try { await onRefresh(); }
    catch (error) {void reportDashboardComponentFailure(error,"compact-native-workspace.tsx"); setCloseRefreshError("The tab closed, but inventory could not refresh. Refresh browsers."); }
    finally {
      requestAnimationFrame(() => {
        const next = root.current?.querySelector<HTMLButtonElement>(".native-workspace-tab[aria-current]")
          ?? root.current?.querySelector<HTMLButtonElement>(".native-workspace-tab")
          ?? root.current?.querySelector<HTMLButtonElement>('button[aria-label="Refresh browsers"]');
        next?.focus();
      });
    }
  };
  useEffect(() => {
    try {
      setCollapsed(localStorage.getItem("native-workspace-rail-collapsed") === "true");
      const stored = Number(localStorage.getItem("native-workspace-rail-width"));
      if (stored >= 180 && stored <= 400) setWidth(stored);
    } catch (error) {void reportDashboardComponentFailure(error,"compact-native-workspace.tsx"); /* Storage denial must not prevent browser operation. */ }
  }, []);
  const saveWidth = (next: number) => {
    const value = Math.max(180, Math.min(400, next));
    setWidth(value);
    try { localStorage.setItem("native-workspace-rail-width", String(value)); } catch (error) {void reportDashboardComponentFailure(error,"compact-native-workspace.tsx"); /* Optional preference. */ }
  };
  const toggleRail = () => setCollapsed(current => {
    try { localStorage.setItem("native-workspace-rail-collapsed", String(!current)); } catch (error) {void reportDashboardComponentFailure(error,"compact-native-workspace.tsx"); /* Optional preference. */ }
    return !current;
  });
  const selectTab = (node: NativeRailBrowser, tab: WorkspaceServiceTab) => {
    launch.leave();
    // Clear all prior target identity together; never retain a peer session/job.
    const url = new URL(window.location.href);
    url.searchParams.delete("native-window");
    url.searchParams.set("view", "workspace:control");
    history.replaceState(history.state, "", `${url.pathname}${url.search}${url.hash}`);
    writeDashboardWorkspaceUrlSelection({
      workspaceId: node.id, browserId: node.browserId ?? null,
      sessionId: tab.ownerSessionId ?? tab.sessionId ?? null,
      tabId: tab.id, profileId: node.profileId ?? null, jobId: null,
    });
    window.dispatchEvent(new PopStateEvent("popstate", { state: history.state }));
    // writeDashboardWorkspaceUrlSelection dispatches the canonical selection event.
  };
  const selectManualTask = async (result: {browserId: string; taskId: string; tabId: string; profileId: string; warning?: string}, follow = true) => {
    if (follow) {
        setLaunchNotice(result.warning || null);
        const url = new URL(window.location.href);
        url.searchParams.delete("native-window");
        url.searchParams.set("view", "workspace:control");
        history.replaceState(history.state, "", `${url.pathname}${url.search}${url.hash}`);
        // Allocation selects the exact task. The existing native consumer still
        // qualifies foreground visibility and supplies all desktop controls.
        writeDashboardWorkspaceUrlSelection({ workspaceId: null, browserId: result.browserId, sessionId: result.taskId, tabId: result.tabId, profileId: result.profileId, jobId: null });
        window.dispatchEvent(new PopStateEvent("popstate", { state: history.state }));
    }
    void onRefresh().catch(error => reportDashboardComponentFailure(error,"compact-native-workspace.tsx"));
  };
  const launch = useWorkspaceLaunch(userLabel, selectManualTask);
  const launchRow = launch.row;
  const readyTabId = launchRow?.result?.tabId;
  const observedReady = useRef<string | null>(null);
  const readyTab = readyTabId ? tabs.find(tab => tab.id === readyTabId || tab.targetId === readyTabId) : undefined;
  useEffect(() => {
    if (!readyTabId) return;
    if (readyTab?.presence?.state === "absent" || closedTabs.has(readyTabId) ||
        (observedReady.current === readyTabId && !readyTab)) launch.clearReady();
    else if (readyTab) observedReady.current = readyTabId;
  }, [readyTab, readyTabId, closedTabs, launch]);
  const focusLaunch = () => {
    launch.follow();
    setCollapsed(false);
    requestAnimationFrame(() => root.current?.querySelector<HTMLElement>("[data-launch-operation]")?.focus());
  };
  const openPicker = (profile?: string) => {
    if (launchRow?.phase === "opening" || launchRow?.phase === "uncertain") {
      focusLaunch();
      return;
    }
    setLaunchProfile(profile);
    setLaunchOpen(true);
  };
  const search = query.trim().toLowerCase();
  const { groups, browserCount, unverifiedTabs } = useMemo(() => buildNativeRailGroups(nodes, liveTabs, closedTabs, query), [nodes, liveTabs, closedTabs, query]);
  const launchGroup = readyTab && groups.find(group => group.visibleTabs.some(tab => tab.id === readyTab.id));
  const showLaunchRow = launchRow && !launchGroup && (!readyTab || !search);
  const railGroups = showLaunchRow ? [null, ...groups] : groups;
  const nativeGroups = useMemo(() => {
    const result = new Map<string, NativeBrowserWindow[]>();
    for (const window of nativeWindows) {
      if (search && !`${window.title} ${window.class} ${window.displayName} Desktop ${window.slot}`.toLowerCase().includes(search)) continue;
      const key = `${window.desktopId}:${window.generation}`;
      const group = result.get(key) ?? []; group.push(window); result.set(key, group);
    }
    return [...result.entries()];
  }, [nativeWindows, search]);
  return (
    <main ref={root} className="native-workspace" style={{ gridTemplateColumns: collapsed ? "40px minmax(0, 1fr)" : `${width}px minmax(0, 1fr)` }}>
      <aside className="native-workspace-rail" aria-label="Browsers and tabs">

        <div className="native-workspace-rail-header">
          {!collapsed && <span title={userLabel}>Browsers {runtimeEnvironment === "development" && <small data-runtime-environment={runtimeEnvironment}>Development</small>}</span>}
          <button type="button" aria-label={collapsed ? "Show browser rail" : "Collapse browser rail"} title={collapsed ? "Show browser rail" : "Collapse browser rail"} onClick={toggleRail}>
            {collapsed ? <PanelLeftOpen size={15} /> : <PanelLeftClose size={15} />}
          </button>
        </div>
        <header className="native-workspace-toolbar">
          <button type="button" aria-label="SiteGuides" title="SiteGuides" onClick={() => {setLabSource(null);setLibrarySection("guides");setLibraryOpen(true)}}><BookOpen size={14} /></button>
          <SanitizerShield selection={sanitizerSelection} controls={sanitizerControls} />
          <SubsystemHealthIndicator inventoryIssue={error} nativeIssue={nativeIssue} loading={loading} />
          <button type="button" aria-label="Open browser" title="Open browser" onClick={() => openPicker()}><Plus size={14} /></button>
          <button type="button" aria-label="Profiles and SiteGuides" title="Profiles and SiteGuides" onClick={() => {setLabSource(null);setLibrarySection("profiles");setLibraryOpen(true)}}><Wrench size={14} /></button>
          <button type="button" aria-label="Refresh browsers" title="Refresh browsers" onClick={() => void onRefresh()}><RefreshCw size={14} /></button>
          {canEndLocalSession && <button type="button" aria-label="End local session" title="End local session" onClick={onLogout}><LogOut size={14} /></button>}
          <button type="button" aria-label="Handoffs" title="Handoffs" onClick={event => { shareFocus.current = event.currentTarget; setHandoffsOpen(true); }}><Link2 size={15} /></button>
        </header>
        <div className="native-workspace-session-context" role="group" aria-label={teachingWindow?.title || selectedTask?.ownerSessionId || "Selected session"}>
          <TeachDesktop target={teachingSelection} findFrame={() => root.current?.querySelector<HTMLIFrameElement>("iframe[data-native-viewer-state]") ?? null} />
          {selectedTask && <BrowserModeButton selectedTabId={selectedTask.id} label={selectedTask.ownerSessionId || selectedTask.sessionId!} profileId={selectedTask.profileId} taskId={selectedTask.sessionId} sessionName={selectedTask.ownerSessionId} inspection={nodes.find(node => node.browserId === selectedTask.browserId)?.browserMode} onRefresh={onRefresh} />}
        </div>
        {!collapsed && <>
          <label className="native-workspace-search"><Search size={13} /><input type="search" aria-label="Search browsers and tabs" placeholder="Find browser or tab" value={query} onChange={event => setQuery(event.target.value)} /></label>
          {liveTabs.some(t=>t.lifetime?.canUseNormalExpiry)&&<button type="button" title="Use normal expiry for selected tabs" aria-label="Use normal expiry for selected tabs" onClick={()=>setExpirySelection([])}><TimerReset size={14}/></button>}
          {expirySelection&&<NormalExpiryDialog tabs={liveTabs.filter(t=>t.lifetime?.canUseNormalExpiry)} initial={expirySelection} onRefresh={onRefresh} onClose={()=>setExpirySelection(null)}/>}
          <nav className="native-workspace-inventory" aria-label="Browser inventory">
            {railGroups.map(group => {
              if (!group && launchRow) return <section key={launchRow.operationId} tabIndex={-1} data-launch-operation={launchRow.operationId}>
                <WorkspaceLaunchRow row={launchRow} retry={launch.retry} choose={() => openPicker()} select={() => {
                  launch.follow();
                  if (launchRow.result) void selectManualTask(launchRow.result);
                }}/>
              </section>;
              if (!group) return null;
              const { node, browserTabs, visibleTabs } = group;
              const open = search ? true : !closedGroups.has(node.id);
              const managedTabs=browserTabs.filter(tab=>tab.managedTask && tab.sessionId && tab.ownerSessionId);
              const modeTab=managedTabs.find(tab=>railTabSelected(tab,selection))??managedTabs[0];
              const visibleSessionIds = new Set<string>();
              return <section key={group === launchGroup ? launchRow?.operationId : node.id} tabIndex={group === launchGroup ? -1 : undefined} data-launch-operation={group === launchGroup ? launchRow?.operationId : undefined}>
                <BrowserModeButton label={node.label} profileId={node.profileId} selectedTabId={modeTab?.id} taskId={modeTab?.sessionId} sessionName={modeTab?.ownerSessionId} inspection={node.browserMode} onRefresh={onRefresh}>
                <button type="button" className="native-workspace-browser" aria-expanded={open} onClick={() => setClosedGroups(current => {
                  const next = new Set(current); if (next.has(node.id)) next.delete(node.id); else next.add(node.id); return next;
                })}><ChevronDown size={12} style={{ transform: open ? undefined : "rotate(-90deg)" }} /><Monitor size={13} /><span>{node.label}<small title={node.profileId ?? undefined}>{browserTabs.find(tab => tab.profileProperties)?.profileProperties?.name ?? node.profileId ?? "Unknown profile"}</small></span><small>{browserTabs.length}</small></button></BrowserModeButton>
                {open && visibleTabs.map(tab => {
                  const showSession = !!(tab.managedTask && tab.sessionId && !visibleSessionIds.has(tab.sessionId));
                  if (tab.sessionId) visibleSessionIds.add(tab.sessionId);
                  return <div key={tab.id}>{showSession && <div className="native-session-heading"><span>{tab.ownerSessionId || tab.sessionId}</span><button type="button" aria-label={`Close ${tab.ownerSessionId || tab.sessionId}`} title={`Close ${tab.ownerSessionId || tab.sessionId}`} onClick={() => void closeSession(tab)}><X size={13} /></button></div>}
                  <NativeTabActions node={node} tab={tab} onProfileChanged={onRefresh} shareBusy={shareBusy} onShare={tab.managedTask ? opener => void shareTab(tab, opener) : undefined} onClosed={() => tabClosed(tab)}><TabExpiryStatus tab={tab} key={tab.lifetime?.deadlineAtMs ?? tab.id}><button aria-describedby={`tab-expiry-${tab.id}`} type="button" className="native-workspace-tab" aria-label={tabDescription(tab)} aria-current={railTabSelected(tab, selection) ? "page" : undefined} onClick={() => selectTab(node, tab)} title={tab.url ?? undefined}><span>{tabDescription(tab)}</span>{tab.ownerSessionId && <small>{tab.ownerSessionId}</small>}<LastSeen at={tab.lastSeenAtMs} /></button></TabExpiryStatus>{tab.lifetime?.canUseNormalExpiry&&<button type="button" title="Use normal expiry" aria-label={`Use normal expiry for ${tabDescription(tab)}`} onClick={()=>setExpirySelection([tab.id])}><TimerReset size={13}/></button>}</NativeTabActions></div>;
                })}
              </section>;
            })}
            {nativeGroups.map(([id, windows]) => {
              const open = search ? true : !closedGroups.has(`native:${id}`);
              return <section key={`native:${id}`}>
                <button type="button" className="native-workspace-browser" aria-expanded={open} onClick={() => setClosedGroups(current => { const next = new Set(current); if (next.has(`native:${id}`)) next.delete(`native:${id}`); else next.add(`native:${id}`); return next; })}><ChevronDown size={12} style={{ transform: open ? undefined : "rotate(-90deg)" }} /><Monitor size={13} /><span>{windows[0].displayName}<small>Desktop {windows[0].slot} · Remote View</small></span><small>{windows.length}</small></button>
                {open && windows.map(window => <div key={window.key} className="native-workspace-browser-row"><button type="button" className="native-workspace-tab" aria-label={window.title} aria-current={nativeSelection === window.key ? "page" : undefined} title="Observed native browser window; managed task actions are unavailable" onClick={() => {launch.leave();onSelectNativeWindow?.(window)}}><span>{window.title}</span>{window.sessionLabel && <small>{window.sessionLabel}</small>}{window.lastKnown && <LastSeen at={window.observedAtMs} />}</button><BrowserModeButton label={window.title} observed onRefresh={onRefresh} /></div>)}
              </section>;
            })}
            {search && (browserCount > 0 || nativeWindows.length > 0) && !groups.length && !nativeGroups.length && <p role="status" className="native-workspace-empty">No matching browsers or tabs</p>}
            {!showLaunchRow && !groups.length && !nativeGroups.length && !search && !nativeIssue && <p className="native-workspace-empty">{loading ? "Loading browsers…" : unverifiedTabs || error ? "Browser presence could not be verified. Refresh browsers to check again." : "No active browsers"}</p>}
          </nav>
        </>}
        {!collapsed && <div role="separator" tabIndex={0} aria-label="Browser rail width" aria-orientation="vertical" aria-valuemin={180} aria-valuemax={400} aria-valuenow={width} className="native-workspace-resize" onKeyDown={event => {
          if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
          event.preventDefault(); saveWidth(event.key === "Home" ? 180 : event.key === "End" ? 400 : width + (event.key === "ArrowLeft" ? -8 : 8));
        }} onPointerDown={event => { drag.current = { x: event.clientX, width }; event.currentTarget.setPointerCapture(event.pointerId); }} onPointerMove={event => { if (drag.current) saveWidth(drag.current.width + event.clientX - drag.current.x); }} onPointerUp={() => { drag.current = null; }} onLostPointerCapture={() => { drag.current = null; }} />}
      </aside>
      <section className="native-workspace-main" aria-label="Browser workspace">
        <SanitizerSuspensionWarning controls={sanitizerControls} />
        {nativeIssue && <div role="status" className="native-workspace-error">{nativeIssue}</div>}
        {launchNotice && <div role="status" className="native-workspace-error">{launchNotice}</div>}
        {closeRefreshError && <div role="alert" className="native-workspace-error">{closeRefreshError}</div>}
        {error && <div role="alert" className="native-workspace-error">{error}</div>}
        <div className="native-workspace-desktop">{selection.tabId && closedTabs.has(selection.tabId) ? <p role="status" className="native-task-message">The selected tab was closed. Select another tab to continue.</p> : children}</div>
      </section>
      <ManualBrowserLaunchDialog initialProfileId={launchProfile} open={launchOpen} onOpenChange={setLaunchOpen} userLabel={userLabel} onLaunch={(intent,browser,version) => {setCollapsed(false);launch.start(intent,browser,version)}} onReturnTask={async profile => {
        if (!profile.browserId || !profile.taskId || !profile.tabId) throw dashboardLocalFailure(new Error("workspace_task_unknown"),"workspace_task_unknown","packages/dashboard/src/components/compact-native-workspace.tsx","CompactNativeWorkspace");
        await selectManualTask({browserId: profile.browserId, taskId: profile.taskId, tabId: profile.tabId, profileId: profile.id});
      }} onCopyProfile={profile => {setLabSource({id:profile.id,name:profile.name,taskId:profile.taskId,sessionName:profile.sessionName,browserId:profile.browserId});setLibrarySection("lab");setLibraryOpen(true)}} />
      <WorkspaceLibraryDialog open={libraryOpen} onOpenChange={setLibraryOpen} initialSection={librarySection} source={labSource} task={selectedTask?.sessionId && (selectedTask.profileId || nodes.find(node=>node.browserId===selectedTask.browserId)?.profileId) ? {taskId:selectedTask.sessionId,profileId:(selectedTask.profileId || nodes.find(node=>node.browserId===selectedTask.browserId)?.profileId)!} : null} onRefresh={onRefresh} diagnosticsHref={diagnosticsHref} onOpenProfile={profileId=>{setLibraryOpen(false);openPicker(profileId)}} />
      <NativeHandoffDrawer open={handoffsOpen} onOpenChange={setHandoffsOpen} busy={shareBusy} error={shareError} sharedLink={sharedLink}
        railWidth={collapsed ? 40 : width} loadRecords={loadHandoffs} records={handoffs} inventoryLoading={!loadHandoffs && loading} inventoryError={!loadHandoffs && error ? "Could not refresh handoffs. Showing the last reported records." : null} onRefresh={onRefresh}
        onReturnFocus={() => shareFocus.current?.focus()} />
    </main>
  );
}
