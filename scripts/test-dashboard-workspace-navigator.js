#!/usr/bin/env node

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const page = readFileSync('packages/dashboard/src/app/page.tsx', 'utf8');
const navigator = readFileSync('packages/dashboard/src/components/workspace-navigator.tsx', 'utf8');
const servicePanel = readFileSync('packages/dashboard/src/components/service-panel.tsx', 'utf8');
const sessionsStore = readFileSync('packages/dashboard/src/store/sessions.ts', 'utf8');
const selectedWorkspaceContextHook = readFileSync('packages/dashboard/src/hooks/use-selected-workspace-context.ts', 'utf8');
const chatStore = readFileSync('packages/dashboard/src/store/chat.ts', 'utf8');
const remoteViewport = readFileSync('packages/dashboard/src/components/workspace-remote-viewport.tsx', 'utf8');
const dashboardApi = readFileSync('packages/dashboard/src/lib/dashboard-api.ts', 'utf8');
const dashboardReadCoordinator = readFileSync('packages/dashboard/src/lib/dashboard-read-coordinator.ts', 'utf8');
const serviceWorkspaces = readFileSync('packages/dashboard/src/lib/service-workspaces.ts', 'utf8');
const workspaceUrl = readFileSync('packages/dashboard/src/lib/workspace-url-selection.ts', 'utf8');
const css = readFileSync('packages/dashboard/src/app/globals.css', 'utf8');
const selector = readFileSync('scripts/dev/select-validation.js', 'utf8');
const readme = readFileSync('README.md', 'utf8');
const dashboardDocs = readFileSync('docs/src/app/dashboard/page.mdx', 'utf8');
const serviceModeDocs = readFileSync('docs/src/app/service-mode/page.mdx', 'utf8');
const commandsDocs = readFileSync('docs/src/app/commands/page.mdx', 'utf8');
const skill = readFileSync('skills/agent-browser/SKILL.md', 'utf8')
  + readFileSync('skills/agent-browser/references/cli-and-service.md', 'utf8');
const cliOutput = readFileSync('cli/src/output.rs', 'utf8');
const cliInstall = readFileSync('cli/src/install.rs', 'utf8');
const dashboardHttp = readFileSync('cli/src/native/stream/http.rs', 'utf8');

assert.match(
  sessionsStore,
  /useSessionsSync\(pollInterval = 10_000\)/,
  'Session and tab polling must use the shared ten-second dashboard freshness bound',
);

assert.match(page, /import \{ CompactNativeWorkspace \} from "@\/components\/compact-native-workspace";/,
  'The default entry must use the qualified native workspace');
assert.doesNotMatch(page, /<AppShell|<WorkspaceNavigator|\.get\("workspace-ui"\)/,
  'The default entry must not mount a competing old shell or require a preview selector');

assert.doesNotMatch(
  page,
  /<SessionTree \/>/,
  'Dashboard page must not render the raw session tree after the workspace navigator refactor',
);

assert.match(page, /function NativeBrowserWorkspace[\s\S]*return <CompactNativeWorkspace/,
  'Desktop and narrow-screen browser routes must share the same workspace');

assert.match(page, /function DashboardDiagnostics[\s\S]*<h1>Diagnostics<\/h1>/,
  'Existing diagnostics must retain a separate optional surface');

assert.match(
  page,
  /fetch\("\/api\/runtime\/manifest", \{ cache: "no-store" \}\)[\s\S]*runtimeManifestIssue\(manifest\)[\s\S]*<RuntimeManifestNotice state=\{runtimeManifest\} \/>/,
  'Dashboard shell must read the live runtime manifest and render a drift warning when the binary/UI contract is stale',
);

assert.match(
  page,
  /fetchSharedRuntimeHealth\(\)[\s\S]*startCompletionDrivenDashboardPoll\(checkRuntimeHealth, 10_000\)[\s\S]*<RuntimeHealthNotice state=\{runtimeHealth\} \/>/,
  'Dashboard shell must poll live runtime health and render executable drift before operator UX degrades',
);

assert.match(
  page,
  /runtimeMultiplicity[\s\S]*runtimeMonitor[\s\S]*runtimeLifecycle[\s\S]*data-runtime-health-summary[\s\S]*legacy daemons[\s\S]*Convergence window[\s\S]*Cleanup obligations[\s\S]*protected[\s\S]*reclaimable[\s\S]*Last retention pass[\s\S]*Blocking incident/,
  'Dashboard runtime health must summarize topology, cleanup accountability, retention, and monitor freshness',
);

assert.match(
  cliInstall,
  /health\["runtimeMultiplicity"\][\s\S]*runtime_multiplicity_report_from_doctor_inputs[\s\S]*health\["runtimeMonitor"\][\s\S]*runtime_monitor_status_json/,
  'Authenticated runtime health must project the shared multiplicity and monitor authorities',
);

assert.match(
  dashboardHttp,
  /path == "\/api\/runtime\/health"[\s\S]*require_authenticated\(&headers, secure_cookie\)[\s\S]*runtime_health_json\(\)/,
  'Runtime health must be exposed only through the authenticated dashboard endpoint',
);

for (const [label, source] of [
  ['README', readme],
  ['dashboard docs', dashboardDocs],
  ['agent-browser skill', skill],
  ['CLI help', cliOutput],
]) {
  assert.match(
    source,
    /agent-browser\.runtime-health\.v1/,
    `${label} must document proactive runtime drift detection`,
  );
}

assert.match(
  css,
  /\.dashboard-runtime-notice[\s\S]*border: 1px solid color-mix\(in srgb, var\(--warning\)/,
  'Dashboard runtime drift warning must have a dedicated visible warning style',
);

assert.match(
  navigator,
  /deriveLiveWorkspaceNodes\(workspaceInput\)/,
  'Workspace navigator must derive live rail rows from the shared WorkspaceNode live projection',
);

assert.match(
  navigator,
  /startTransition\(\(\) => \{[\s\S]*setServiceStatus[\s\S]*setServiceContracts[\s\S]*setBrowserCapabilityRegistry/,
  'Workspace navigator must schedule service-state refreshes as non-urgent updates so scrolling and typing stay responsive',
);

assert.match(
  dashboardApi,
  /SHARED_SERVICE_READ_TTL_MS = 10_000[\s\S]*fetchSharedServiceStatus[\s\S]*fetchCoordinatedDashboardRead\(`\$\{SERVICE_API_BASE\}\/status\?projection=dashboard-summary`/,
  'Dashboard components must share one bounded Service Status projection instead of downloading independent multi-megabyte copies',
);

assert.match(
  dashboardApi,
  /RUNTIME_STATIC_READ_TTL_MS = 5 \* 60_000[\s\S]*cacheGroup: RUNTIME_STATIC_READ_GROUP[\s\S]*observedRuntimeGeneration !== generation[\s\S]*invalidateCoordinatedDashboardReadGroup/,
  'Static contracts and capability reads must be bounded and invalidated when the installed runtime generation changes',
);

assert.match(
  dashboardReadCoordinator,
  /class DashboardReadCoordinator[\s\S]*flights = new Map[\s\S]*snapshots = new Map/,
  'Dashboard read sharing must be owned by one per-document coordinator',
);

for (const [label, source] of [
  ['workspace navigator', navigator],
  ['service panel', servicePanel],
  ['selected workspace context', selectedWorkspaceContextHook],
]) {
  assert.match(
    source,
    /fetchSharedServiceStatus\((?:revalidate)?\)/,
    `${label} must use the shared Service Status flight and freshness window`,
  );
}

assert.match(
  navigator,
  /const deferredQuery = useDeferredValue\(query\)[\s\S]*const text = deferredQuery\.trim\(\)\.toLowerCase\(\)/,
  'Workspace navigator must defer query filtering so large workspace lists do not block input',
);

assert.match(
  navigator,
  /fetchSharedServiceStatus\(\)/,
  'Workspace navigator must read service-owned state from the service status endpoint',
);

assert.match(
  dashboardApi,
  /export const SERVICE_API_BASE = "\/api\/service";[\s\S]*sessionTabsApiUrl\(port: number\)[\s\S]*\/api\/session-tabs\?port=/,
  'Dashboard browser clients must use same-origin API URLs so public dashboard fetches do not target the viewer localhost',
);

assert.match(
  dashboardApi,
  /sessionScreenshotApiUrl\(port: number, targetId\?: string \| null\)[\s\S]*\/api\/session-screenshot\?/,
  'Dashboard browser clients must use same-origin screenshot URLs for read-only foreign CDP snapshot viewing',
);

assert.match(
  remoteViewport,
  /function buildWorkspaceFrameUrl[\s\S]*if \(isGuacamoleClientFrameUrl\(resolved\)\) return resolved\.toString\(\);[\s\S]*resolved\.searchParams\.set\("agentBrowserViewport"/,
  'Workspace viewport must preserve Guacamole hash-client iframe URLs instead of adding dashboard query params before the hash route',
);

assert.match(
  remoteViewport,
  /function isCdpSnapshotStream[\s\S]*WorkspaceCdpSnapshotViewer[\s\S]*window\.setInterval\(fetchSnapshot, 750\)/,
  'Workspace viewport must render foreign CDP snapshot streams through responsive screenshot polling',
);

assert.match(
  remoteViewport,
  /const selectedProjection = projection\.selected;[\s\S]*const browser = selectedProjection\?\.browser \?\? null;[\s\S]*const stream = selectedProjection\?\.stream \?\? null/,
  'Workspace viewport must use any selected embeddable navigator stream as fallback, including manual-runtime RDP streams without a service-owned browser record',
);

assert.match(
  remoteViewport,
  /snapshotStream \? null : resolveWorkspaceStreamUrl\(stream, "external"\)/,
  'Foreign CDP snapshot streams must not expose remote-route external takeover controls',
);

assert.match(
  remoteViewport,
  /function isGuacamoleClientFrameUrl\(url: URL\)[\s\S]*url\.hash\.startsWith\("#\/client\/"\)/,
  'Workspace viewport must recognize Guacamole client hash routes before applying iframe cache-busting query params',
);

assert.match(
  sessionsStore,
  /fetchCoordinatedDashboardRead\([\s\S]*sessionTabsApiUrl\(s\.port\)/,
  'Workspace tab polling must use the same-origin dashboard session-tabs proxy',
);

for (const [label, source, guard] of [
  ['session synchronization', sessionsStore, 'fetchInFlightRef'],
  ['workspace navigator status', navigator, 'serviceStatusInFlightRef'],
  ['service panel status', servicePanel, 'serviceFetchInFlightRef'],
]) {
  assert.match(
    source,
    new RegExp(`${guard}\\.current[\\s\\S]*return[\\s\\S]*${guard}\\.current = true[\\s\\S]*finally[\\s\\S]*${guard}\\.current = false`),
    `${label} must not start a new polling cycle while its prior cycle is still in flight`,
  );
}

// The selected workspace hook shares a promise and queues explicit refresh.
// test:native-handoff-policy-refresh verifies that scheduling in Chromium.

for (const [label, text] of [
  ['workspace navigator', navigator],
  ['workspace remote viewport', remoteViewport],
  ['service panel', servicePanel],
  ['chat store', chatStore],
]) {
  assert.doesNotMatch(
    text,
    /NEXT_PUBLIC_DAEMON_URL|const DAEMON_URL|http:\/\/localhost:\$\{/,
    `${label} must not build browser-side API fetches from localhost or NEXT_PUBLIC_DAEMON_URL`,
  );
}

assert.match(
  workspaceUrl,
  /DASHBOARD_WORKSPACE_QUERY_KEYS = \[[\s\S]*"workspace"[\s\S]*"browser"[\s\S]*"session"[\s\S]*"tab"[\s\S]*"profile"[\s\S]*"job"[\s\S]*\] as const;/,
  'Workspace URL helper must define durable query keys plus the internal job key for related-record jumps',
);

assert.match(
  serviceWorkspaces,
  /function primaryServiceTab\(tabs: WorkspaceServiceTab\[\]\)[\s\S]*serviceWorkspaceTabScore[\s\S]*targetId: tab\.targetId/,
  'Workspace nodes must prefer live non-blank service tabs and retain target IDs for remote-control routing',
);

assert.match(
  workspaceUrl,
  /function readDashboardWorkspaceUrlSelection[\s\S]*params\.get\("workspace"\)[\s\S]*params\.get\("browser"\)[\s\S]*params\.get\("session"\)[\s\S]*params\.get\("tab"\)[\s\S]*params\.get\("profile"\)[\s\S]*params\.get\("job"\)/,
  'Workspace navigator must restore workspace selection identity from URL query params',
);

assert.match(
  workspaceUrl,
  /function writeDashboardWorkspaceUrlSelection[\s\S]*params\.set\(key, value\)[\s\S]*window\.history\.pushState\(state, "", nextUrl\)[\s\S]*dispatchDashboardWorkspaceSelectionChange\(selection\)/,
  'Workspace navigator must write selected workspace identity through browser history',
);

assert.match(
  navigator,
  /window\.addEventListener\("popstate", onPopState\)[\s\S]*window\.addEventListener\(DASHBOARD_WORKSPACE_SELECTION_EVENT, onUrlSelectionChange\)/,
  'Workspace navigator must listen for back-forward navigation and service-panel related-record selection',
);

assert.match(
  navigator,
  /workspaceUrlSelectionScore[\s\S]*selection\.workspaceId[\s\S]*selection\.browserId[\s\S]*selection\.sessionId[\s\S]*selection\.tabId[\s\S]*selection\.profileId[\s\S]*selection\.jobId/,
  'Workspace navigator must match URL selection against workspace, browser, session, tab, profile, and job identities',
);

assert.match(
  navigator,
  /function inventoryClassLabel\(node: WorkspaceNode\)[\s\S]*node\.inventoryClass\.replaceAll\("-", " "\)[\s\S]*<span>Class<\/span>[\s\S]*<strong>\{inventoryClassLabel\(node\)\}<\/strong>/,
  'Workspace detail inspector must show the canonical workspace inventory class',
);

assert.match(
  navigator,
  /selectNode\(bestNode, \{[\s\S]*focusDaemon: false,[\s\S]*persistUrl: false,[\s\S]*\}\);[\s\S]*updateDashboardWorkspaceUrlSelection\(\{ workspaceId: bestNode\.id \}, "replace"\)/,
  'Workspace navigator must fill only the derived workspace id when restoring URL selection so related-record jumps do not regain stale browser or session params',
);

assert.match(
  navigator,
  /lastScrolledSelectionRef[\s\S]*document\.querySelector\("\.workspace-nav-row-selected"\)[\s\S]*scrollIntoView\(\{ block: "center", inline: "nearest" \}\)/,
  'Workspace navigator must scroll restored selections into view so refresh persistence is visible',
);

assert.doesNotMatch(
  page,
  /params\.delete\("workspace"\)/,
  'Dashboard route changes must preserve workspace selection params instead of resetting to the home view',
);

assert.match(
  servicePanel,
  /url\.searchParams\.set\("view", `service:\$\{workspace\}`\);/,
  'Service panel tabs must use view=service:<tab> instead of overwriting the workspace selection param',
);

assert.match(
  servicePanel,
  /window\.history\.pushState\(\{ dashboardSection: "service", serviceView: workspace \}, "", nextUrl\);[\s\S]*const dispatchSelectionChange[\s\S]*new CustomEvent\(DASHBOARD_WORKSPACE_SELECTION_EVENT, \{ detail: readDashboardWorkspaceUrlSelection\(\) \}\)[\s\S]*dispatchSelectionChange\(\);[\s\S]*window\.setTimeout\(dispatchSelectionChange, 0\)/,
  'Service panel view changes must notify the workspace navigator after preserving the current record identity in the URL and after Next router state settles',
);

assert.match(
  servicePanel,
  /updateDashboardWorkspaceUrlSelection\(\{[\s\S]*workspaceId: null[\s\S]*browserId: null[\s\S]*sessionId: null[\s\S]*tabId: null[\s\S]*profileId: null[\s\S]*jobId: null[\s\S]*\.\.\.selection[\s\S]*\}, mode\)/,
  'Service panel related-record clicks must clear stale workspace identity before selecting a browser, profile, session, tab, or job',
);

assert.match(
  servicePanel,
  /window\.addEventListener\(DASHBOARD_WORKSPACE_SELECTION_EVENT, onWorkspaceSelectionChange\)/,
  'Service panel must observe workspace selection URL changes from the navigator',
);

assert.match(
  servicePanel,
  /workspaceUrlSelection\.browserId[\s\S]*inspectBrowser\(browser, \{ historyMode: "replace", syncWorkspace: false \}\)[\s\S]*workspaceUrlSelection\.profileId[\s\S]*inspectProfileAllocation\(allocation, \{ historyMode: "replace", syncWorkspace: false \}\)[\s\S]*workspaceUrlSelection\.sessionId[\s\S]*inspectSession\(session, \{ historyMode: "replace", syncWorkspace: false \}\)[\s\S]*workspaceUrlSelection\.tabId[\s\S]*inspectTab\(tab, \{ historyMode: "replace", syncWorkspace: false \}\)[\s\S]*workspaceUrlSelection\.jobId[\s\S]*inspectJob\(job, \{ historyMode: "replace", syncWorkspace: false \}\)/,
  'Service panel must synchronize browser, profile, session, tab, and job URL selection into the center view and inspector',
);

assert.match(
  servicePanel,
  /const selectProfileById[\s\S]*if \(allocation\) void inspectProfileAllocation\(allocation\);[\s\S]*selectWorkspaceTab\("profiles"\);[\s\S]*const selectSessionById[\s\S]*if \(session\) inspectSession\(session\);[\s\S]*selectWorkspaceTab\("sessions"\);[\s\S]*const selectTabById[\s\S]*if \(tab\) inspectTab\(tab\);[\s\S]*selectWorkspaceTab\("tabs"\);[\s\S]*const selectJobById[\s\S]*if \(job\) void inspectJob\(job\);[\s\S]*selectWorkspaceTab\("jobs"\);/,
  'Service inspector related-record actions must write the selected record identity before pushing the service view, avoiding stale Next router query replay',
);

assert.match(
  navigator,
  /serviceBrowsers: Object\.values\(serviceState\?\.browsers \?\? \{\}\)[\s\S]*serviceSessions: Object\.values\(serviceState\?\.sessions \?\? \{\}\)[\s\S]*serviceTabs: Object\.values\(serviceState\?\.tabs \?\? \{\}\)[\s\S]*profileAllocations: serviceStatus\?\.profileAllocations \?\? \[\][\s\S]*jobs: Object\.values\(serviceState\?\.jobs \?\? \{\}\)[\s\S]*incidents: serviceState\?\.incidents \?\? \[\]/,
  'Workspace navigator must feed browser, session, tab, profile, job, and incident state into WorkspaceNode derivation',
);

assert.match(
  navigator,
  /type LiveWorkspaceScope = "all" \| "active" \| "needs-attention" \| "detected"[\s\S]*LIVE_WORKSPACE_SCOPES: LiveWorkspaceScope\[\] = \["all", "active", "needs-attention", "detected"\]/,
  'Workspace navigator live rail scope tabs must include all, owned, attention, and detected live targets',
);

assert.match(
  navigator,
  /deriveLiveWorkspaceNodes[\s\S]*const liveRailNodes = useMemo\(\(\) => deriveLiveWorkspaceNodes\(workspaceInput\), \[workspaceInput\]\)[\s\S]*<WorkspaceGroup[\s\S]*title="Agent-browser owned"[\s\S]*nodes=\{grouped\.active\}[\s\S]*<WorkspaceGroup[\s\S]*title="Detected non-owned browsers"[\s\S]*nodes=\{grouped\.detected\}[\s\S]*<WorkspaceGroup[\s\S]*title="Needs attention"[\s\S]*nodes=\{grouped\["needs-attention"\]\}/,
  'Workspace navigator must keep live attention rows visible at the bottom while separating owned work from detected non-owned browsers',
);

assert.match(cliOutput, /default native browser workspace[\s\S]*Diagnostics at \/service/,
  'CLI help must describe the default workspace and optional diagnostics');

assert.doesNotMatch(
  cliOutput,
  /left workspace navigator groups Active, Attention, and Retained browser work/,
  'CLI dashboard help must not describe retained history as part of the live workspace navigator',
);

assert.doesNotMatch(
  navigator,
  /dismissAttentionNode|restoreDismissedAttention|DISMISSED_ATTENTION_STORAGE_KEY/,
  'Workspace navigator must not hide live attention rows behind dismissible local state',
);

assert.match(
  navigator,
  /LIVE_WORKSPACE_SCOPES\.map\(\(value\)[\s\S]*title="Detected non-owned browsers"[\s\S]*rowWindow=\{WORKSPACE_ACTIVE_ROW_WINDOW\}/,
  'Workspace navigator must remove retained history from the live rail and window detected non-owned browsers',
);

assert.match(
  navigator,
  /const WORKSPACE_ACTIVE_ROW_WINDOW = 64;[\s\S]*rowWindow=\{WORKSPACE_ACTIVE_ROW_WINDOW\}/,
  'Workspace navigator must window large live control groups so mobile workspaces stay responsive',
);

assert.match(
  navigator,
  /EMPTY_LAUNCHER_PREVIEW[\s\S]*const launcherPreview = useMemo\(\(\) => \{[\s\S]*if \(!newSessionOpen\) return EMPTY_LAUNCHER_PREVIEW;[\s\S]*deriveLauncherEligibilityPreview/,
  'Workspace navigator must not derive the launcher browser/profile matrix until the launcher dialog is open',
);

assert.match(
  navigator,
  /dispatchCreateSession[\s\S]*dispatchCloseSession[\s\S]*dispatchKillSession[\s\S]*dispatchCloseAllSessions[\s\S]*dispatchAddTab[\s\S]*dispatchSwitchTab/,
  'Workspace navigator must preserve existing daemon session create, close, kill, close-all, add-tab, and switch-tab actions',
);

assert.match(
  navigator,
  /const operatorControlIds: WorkspaceNodeActionId\[\] = \["control", "view"\][\s\S]*for \(const id of operatorControlIds\)[\s\S]*candidate\.id === id && candidate\.enabled[\s\S]*const preferredIds: WorkspaceNodeActionId\[\] = \["repair", "focus", "launch", "seed"\]/,
  'Workspace navigator primary actions must prefer service-owned Control and View, then recovery, before daemon Focus, Launch, or Seed',
);

assert.match(
  navigator,
  /function pushWorkspaceViewportSelectionUrl[\s\S]*url\.searchParams\.set\("view", `workspace:\$\{mode\}`\)[\s\S]*DASHBOARD_WORKSPACE_QUERY_KEYS/,
  'Workspace navigator must be able to route launch responses directly into the embedded workspace viewport',
);

assert.match(
  navigator,
  /function extractServiceRequestWorkspaceIdentity[\s\S]*browserId[\s\S]*sessionId[\s\S]*tabId[\s\S]*profileId/,
  'Workspace launch submission must extract browser, session, tab, and profile identity from service responses when available',
);

assert.match(
  navigator,
  /createLauncherSessionArgsFromAccessPlan\(accessPlan,[\s\S]*sessionName[\s\S]*executableId: row\.executableId[\s\S]*browserHostId: row\.browserHostId[\s\S]*execCommand\(args\)/,
  'Workspace launcher must start the selected browser/profile combo as its own daemon session instead of sending the request to an existing backend browser',
);

assert.match(
  navigator,
  /if \(action\.id === "launch" && node\.profileId\)[\s\S]*setLauncherRequestedProfileId\(node\.profileId\)[\s\S]*setProfileDiscoveryQuery\(""\)[\s\S]*setNewSessionOpen\(true\)/,
  'Profile workspace Launch must open the service-owned launcher for that exact stored profile',
);

assert.match(
  navigator,
  /launcherRequestedProfileId[\s\S]*launcherPreview\.rows\.find\(\(candidate\) => candidate\.profileId === launcherRequestedProfileId\)[\s\S]*setSelectedLauncherRowId\(row\.id\)[\s\S]*fetchLauncherAccessPlan\(row\)/,
  'Opening a profile launcher must select the matching profile row and fetch its no-launch access plan',
);

assert.match(
  navigator,
  /const launchedBrowserId = `session:\$\{sessionName\}`[\s\S]*freshStatus\?\.service_state\?\.browsers\?\.\[launchedBrowserId\][\s\S]*activeSessionIds\?\.includes\(sessionName\)[\s\S]*launchViewStream\(browser\)[\s\S]*setNewSessionOpen\(false\)[\s\S]*pushWorkspaceViewportSelectionUrl[\s\S]*pushServiceJobsView\(identity\.jobId\)/,
  'Workspace launcher must close after submit and prefer opening the launched session Guacamole viewport before falling back to Jobs',
);

assert.match(
  navigator,
  /useState<LauncherDisplayIsolation>\("shared_display"\)[\s\S]*useState<LauncherViewStreamPreference>\("rdp_gateway"\)[\s\S]*useState<LauncherControlInputPreference>\("manual_attached_desktop"\)/,
  'Workspace launcher defaults must request the shared remote desktop with RDP gateway control instead of launching an invisible local-headless tab',
);

assert.match(
  navigator,
  /params\.set\("displayIsolation", launcherDisplayIsolation\)[\s\S]*params\.set\("viewStreamProvider", launcherViewStreamProvider\)[\s\S]*params\.set\("browserHost", "remote_headed"\)[\s\S]*params\.set\("controlInputProvider", launcherControlInputProvider\)/,
  'Workspace launcher access-plan requests must preserve selected remote view and control posture before launch',
);

assert.doesNotMatch(
  navigator,
  /setLauncherDisplayIsolation\("service_default"\)|setLauncherViewStreamProvider\("service_default"\)|setLauncherControlInputProvider\("service_default"\)/,
  'Workspace launcher planning must not reset user-selected RDP and control posture back to service defaults',
);

assert.doesNotMatch(
  navigator,
  /preview\.rows\.slice\(/,
  'Workspace launcher must not hide browser/profile combinations behind a hard-coded visible row cap',
);

assert.match(
  navigator,
  /const rows = preview\.rows;[\s\S]*eligible: preview\.summary\.eligible[\s\S]*needsOperatorAction: preview\.summary\.needsOperatorAction[\s\S]*blocked: preview\.summary\.blocked[\s\S]*accessPlanFetched: preview\.summary\.accessPlanFetched/,
  'Workspace launcher summary must reflect the full browser/profile combination set',
);

assert.match(
  navigator,
  /const LAUNCHER_ROW_WINDOW = 48;[\s\S]*discoveryByProfileId\.has\(row\.profileId\)[\s\S]*const visibleRows = filteredRows\.slice\(0, visibleRowCount\)[\s\S]*workspace-launcher-show-more/,
  'Workspace launcher must apply server-ranked profile discovery and incrementally render large browser/profile sets without changing full-count summaries',
);

assert.match(
  navigator,
  /fetchWithTimeout\(`\$\{serviceBase\(activePort\)\}\/profiles\/lookup\?\$\{params\.toString\(\)\}`\)[\s\S]*setProfileDiscovery\(json\.data\)/,
  'Workspace launcher identity search must use the service profile lookup contract as its authority',
);

assert.match(
  navigator,
  /Open website in new tab[\s\S]*View or control[\s\S]*Seed login[\s\S]*Inspect holder/,
  'Workspace launcher must render concrete server-recommended profile actions',
);

assert.match(
  navigator,
  /node\.takeover\?\.ownerLabel[\s\S]*node\.takeover\?\.queueImpact/,
  'Workspace navigator search must include human takeover owner and queue-impact text',
);

assert.match(
  navigator,
  /node\.profileActionability\?\.recommendedAction[\s\S]*node\.profileActionability\?\.reason[\s\S]*node\.profileActionability\?\.ownerBrowserId/,
  'Workspace navigator search must include shared-profile actionability and owner text',
);

assert.match(
  navigator,
  /function profileActionLabel\(action: WorkspaceProfileActionabilityAction\)[\s\S]*openSharedProfileTab[\s\S]*Open tab in owner[\s\S]*Profile action/,
  'Workspace navigator detail must expose the projected shared-profile action instead of only raw profile lock state',
);

assert.match(
  navigator,
  /function serviceOwnedAddTabRequest\(node: WorkspaceNode\)[\s\S]*recommendedAction !== "openSharedProfileTab"[\s\S]*action: "tab_new"[\s\S]*browserId: node\.browserId[\s\S]*sessionName[\s\S]*runtimeProfile[\s\S]*profileActionability/,
  'Workspace navigator service-owned add-tab must build a routed tab_new service request from profile actionability',
);

assert.match(
  navigator,
  /action\.id === "add-tab" && node\.profileActionability\?\.recommendedAction === "openSharedProfileTab"[\s\S]*fetchWithTimeout\(`\$\{serviceBase\(activePort\)\}\/request`[\s\S]*JSON\.stringify\(request\)[\s\S]*extractServiceRequestWorkspaceIdentity\(json\.data\)[\s\S]*fetchServiceStatus\(\)[\s\S]*selectionForLaunchedBrowser/,
  'Workspace navigator service-owned add-tab action must post to service_request, refresh status, and select the returned browser/tab identity',
);

assert.match(
  navigator,
  /function nodeStatusLabel\(node: WorkspaceNode\): string \{[\s\S]*if \(node\.takeover\?\.active\) return "takeover";[\s\S]*if \(node\.state === "blocked"\) return "needs review";/,
  'Workspace navigator rows must label service-owned human takeover state directly and avoid raw blocked wording',
);

assert.match(
  navigator,
  /function primaryAction\(node: WorkspaceNode\)[\s\S]*const operatorControlIds: WorkspaceNodeActionId\[\] = \["control", "view"\][\s\S]*candidate\.id === id && candidate\.enabled[\s\S]*if \(node\.takeover\?\.active\) \{[\s\S]*action\.id === "resume"/,
  'Workspace navigator primary action must prefer remote Control/View for takeover rows before falling back to disabled Resume',
);

assert.match(
  navigator,
  /actionId === "resume" \|\| actionId === "repair"\) return <RotateCcw/,
  'Workspace navigator takeover Resume affordance must use a familiar resume icon',
);

assert.match(
  navigator,
  /function WorkspaceNodeDetail[\s\S]*processIndicatorItems\(node\)[\s\S]*Selected workspace detail[\s\S]*onAction/,
  'Workspace navigator must show inspectable selected-row detail with process indicators and actions',
);

assert.match(
  navigator,
  /pushWorkspaceViewportUrl\(node, node\.viewStream\.controllable \? "control" : "view"\)/,
  'Selecting a workspace with an embeddable stream must open the workspace viewport route',
);

assert.match(page, /function NativeBrowserWorkspace[\s\S]*useSelectedWorkspaceContext\(true, workspaceViewPreferences\.snapshot, true\)[\s\S]*<WorkspaceRemoteViewport[\s\S]*selectedWorkspaceContext=\{selectedWorkspace\.context\}[\s\S]*function DashboardDiagnostics[\s\S]*useSelectedWorkspaceContext\(true, workspaceViewPreferences\.snapshot\)[\s\S]*<WorkspaceSelectionPanel context=\{selectedWorkspace\.context\}/,
  'The default viewport and diagnostic tools must retain authoritative selection context');

assert.match(
  serviceWorkspaces,
  /const hasBrowserEvidence = tabs\.length > 0[\s\S]*const hasDetectedReachableEvidence = detectedExternal && portRegistered[\s\S]*const live = portRegistered && \(hasBrowserEvidence \|\| hasDetectedReachableEvidence\)[\s\S]*const viewStream = detectedExternal \? foreignCdpSnapshotViewStream\(session, live\) : daemonViewStream\(session, live\)[\s\S]*function daemonViewStream\(session: SessionInfo, live: boolean\)[\s\S]*provider: "cdp_screencast"[\s\S]*function foreignCdpSnapshotViewStream\(session: SessionInfo, live: boolean\)[\s\S]*provider: "cdp_snapshot"/,
  'Daemon workspace rows must require tab evidence for screencast streams while detected external CDP rows may stay visible from reachability evidence through read-only snapshots',
);

assert.match(
  serviceWorkspaces,
  /process: portRegistered[\s\S]*cdpPort: session\.cdpPort \?\? \(detectedExternal \? session\.port : null\)[\s\S]*streamPort: detectedExternal \? null : session\.port[\s\S]*running: live/,
  'Daemon workspace rows must keep detected CDP ports separate from agent-browser stream ports',
);

assert.match(
  navigator,
  /<AlertDialog[\s\S]*pendingDangerAction[\s\S]*Confirm/,
  'Workspace navigator destructive actions must use shadcn AlertDialog instead of native dialogs',
);

assert.match(
  navigator,
  /const closeServiceOwnedBrowser = useCallback\(async \(node: WorkspaceNode\)[\s\S]*const sessionName = node\.serviceSessionId[\s\S]*action: "service_browser_close"[\s\S]*\.\.\.browserRowCloseRoute\(browserId, sessionName\)[\s\S]*await fetchServiceStatus\(\)/,
  'Workspace navigator Close must route to the selected browser daemon by stable browser and session identity, then refresh state',
);

assert.match(
  navigator,
  /const confirmDangerAction = useCallback\(async \(\) => \{[\s\S]*pendingDangerAction\.node\?\.source === "service-browser"[\s\S]*await closeServiceOwnedBrowser\(pendingDangerAction\.node\)/,
  'Close confirmation must route service browser nodes through service_browser_close instead of requiring a daemon port',
);

assert.match(
  navigator,
  /pendingDangerAction\?\.node\?\.source === "service-browser"[\s\S]*Close browser[\s\S]*Politely close the service-owned browser/,
  'Service browser close must use browser-specific confirmation copy',
);


assert.match(
  css,
  /\.workspace-nav-header[\s\S]*\.workspace-nav-scope[\s\S]*grid-template-columns: repeat\(4, minmax\(0, 1fr\)\)[\s\S]*\.workspace-nav-dismissed-restore[\s\S]*\.workspace-nav-row[\s\S]*grid-template-columns: minmax\(0, 1fr\) auto/,
  'Workspace navigator CSS must keep compact controls and stable row dimensions',
);

assert.match(
  css,
  /\.workspace-nav-scroll[\s\S]*overflow-y: auto[\s\S]*touch-action: pan-y[\s\S]*-webkit-overflow-scrolling: touch[\s\S]*@media \(max-width: 767px\)[\s\S]*\.dashboard-mobile-panel\[data-state="active"\][\s\S]*\.workspace-nav-row-side \.workspace-nav-icon-action[\s\S]*display: none[\s\S]*\.workspace-nav-row-selected \.workspace-nav-row-side \.workspace-nav-icon-action[\s\S]*display: inline-flex/,
  'Workspace navigator mobile CSS must keep the pane scrollable and hide tile controls until a row is selected or focused',
);

assert.doesNotMatch(
  css,
  /hsl\(var\(--/,
  'Workspace navigator CSS must use the app color variables directly instead of invalid hsl(var(--color-token)) syntax',
);

assert.match(
  selector,
  /pnpm test:dashboard-workspace-navigator/,
  'Validation selector must recommend the focused workspace navigator test',
);

for (const [label, text] of [
  ['README', readme],
  ['dashboard docs', dashboardDocs],
  ['service mode docs', serviceModeDocs],
  ['commands docs', commandsDocs],
  ['skill', skill],
  ['CLI help', cliOutput],
]) {
  assert.match(
    text,
    /view=service:|service:&lt;name&gt;|service:<name>/,
    `${label} must document service record tabs through view=service:<name>`,
  );
}

for (const [label, text] of [
  ['README', readme],
  ['dashboard docs', dashboardDocs],
  ['service mode docs', serviceModeDocs],
  ['skill', skill],
  ['CLI help', cliOutput],
]) {
  assert.match(
    text,
    /workspace[\s\S]*browser[\s\S]*session[\s\S]*tab[\s\S]*profile[\s\S]*job/,
    `${label} must document selected workspace identity query parameters`,
  );
}

for (const [label, text] of [
  ['README', readme],
  ['dashboard docs', dashboardDocs],
  ['service mode docs', serviceModeDocs],
  ['skill', skill],
]) {
  assert.doesNotMatch(
    text,
    /\/service\?workspace=<name>|\?workspace=<\/code>|\/service\?workspace=&lt;name&gt;/,
    `${label} must not document service record tabs as /service?workspace=<name>`,
  );
}

const appOwnedOpen = navigator.match(
  /if \(action.id === "launch" && node.profileId\?\.startsWith\("im-receipts-google-"\)\) \{([\s\S]*?)^    \}/m,
)?.[1];
assert.ok(appOwnedOpen, 'Google enrollments must have their own Open action');
assert.match(appOwnedOpen, /\/im-receipts\/live-view/);
assert.match(appOwnedOpen, /JSON\.stringify\(\{ profileId: node.profileId \}\)/);
assert.match(appOwnedOpen, /window\.location\.assign\(viewer.href\)/);
assert.doesNotMatch(appOwnedOpen, /setNewSessionOpen|execCommand/);
assert.match(appOwnedOpen, /result.error !== "google_browser_profile_not_enrolled"/);
assert.match(appOwnedOpen, /catch \(error\) \{[\s\S]*setServiceError[\s\S]*return;/);

assert.match(appOwnedOpen, /imReceiptsBrowserViewError\(result.error\)/);
for (const error of ["assignment_required", "assignment_stale", "owner_unverified", "profile_idle"]) {
  assert.ok(navigator.includes(`case "google_remote_view_${error}":`), `Missing viewer feedback for ${error}`);
}

const compact = readFileSync('packages/dashboard/src/components/compact-native-workspace.tsx', 'utf8');
const library = readFileSync('packages/dashboard/src/components/workspace-library-dialog.tsx', 'utf8');
const profileLibrary = readFileSync('packages/dashboard/src/components/profile-library.tsx', 'utf8');
const manual = readFileSync('packages/dashboard/src/components/manual-browser-launch-dialog.tsx', 'utf8');
assert.match(page, /<NativeBrowserWorkspace[\s\S]*<CompactNativeWorkspace/);
assert.match(compact, /<ManualBrowserLaunchDialog/);
assert.match(compact, /<WorkspaceLibraryDialog/);
assert.match(library, /<ProfileLibrary onOpenProfile=/);
assert.match(profileLibrary, /openProfile\(row.profile.id\)/);
assert.match(profileLibrary, /await requestImReceiptsBrowserView\(profileId\)/);
assert.match(manual, /await requestImReceiptsBrowserView\(appProfile\)/);

const {requestImReceiptsBrowserView} = await import('../packages/dashboard/src/lib/im-receipts-browser.ts');
const profileId = 'im-receipts-google-messages-main';
const viewerUrl = 'https://remote-view.example.test/view/exact-window';
const requestViewer = (payload, status = 200) => async (url, init) => {
  assert.equal(url, '/api/service/im-receipts/live-view');
  assert.equal(init.method, 'POST');
  assert.deepEqual(JSON.parse(init.body), {profileId});
  assert.equal(init.redirect, 'error');
  return Response.json(payload, {status});
};
assert.equal(await requestImReceiptsBrowserView(profileId,
  requestViewer({success:true,data:{url:viewerUrl}})), viewerUrl);
assert.equal(await requestImReceiptsBrowserView(profileId,
  requestViewer({success:false,error:'google_browser_profile_not_enrolled'},409)), null);
assert.equal(await requestImReceiptsBrowserView('ordinary-profile', () => assert.fail('Unexpected owner request')), null);
await assert.rejects(requestImReceiptsBrowserView(profileId,
  requestViewer({success:false,error:'google_remote_view_owner_unverified'},409)), /could not verify/);
await assert.rejects(requestImReceiptsBrowserView(profileId,
  requestViewer({success:true,data:{url:'https://remote-view.example.test/view/exact-window?unexpected=1'}})), /invalid/);

console.log('Dashboard workspace routing and retained compatibility checks passed');


assert.match(
  navigator,
  /const fetchLauncherAccessPlan = useCallback\(async \(row: LauncherEligibilityRow\)[\s\S]*?params\.set\("runtimeProfile", row\.profileId\)[\s\S]*?\/access-plan\?/,
  'The launcher must explicitly select the enrolled runtime profile so a readiness hint cannot substitute the browser-build default',
);

const appOwnedTakeControl = navigator.match(
  /if \(action.id === "take-im-receipts-control" && node.profileId\) \{([\s\S]*?)^    \}/m,
)?.[1];
assert.ok(appOwnedTakeControl, 'Google enrollment must require an explicit Take control action');
assert.match(serviceWorkspaces, /id: "take-im-receipts-control", label: "Take control"/);
assert.match(appOwnedTakeControl, /\/im-receipts\/take-control/);
assert.match(appOwnedTakeControl, /profileId: node.profileId, operationId: crypto\.randomUUID\(\)/);
assert.match(appOwnedTakeControl, /window\.location\.assign\(viewer.href\)/);
assert.doesNotMatch(appOwnedOpen, /take-control|operationId/);
