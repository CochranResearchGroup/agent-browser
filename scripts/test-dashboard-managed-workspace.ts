import assert from 'node:assert/strict';
import { tabDescription } from '../packages/dashboard/src/lib/tab-description.ts';
import { managedWorkspaceSources, managedWorkspaceViewport } from '../packages/dashboard/src/lib/managed-workspace.ts';

const sources = managedWorkspaceSources({
  schemaVersion: 'agent-browser.managed-workspace.v1', source: 'managed-owner', observedAtMs: Date.now(),
  profiles: { p: { id: 'p', name: 'My retained browser', kind: 'named' } },
  browsers: { b: { id: 'b', profileId: 'p', pid: 42, browserMode: { schemaVersion: 'agent-browser.browser-mode.v1', browserId: 'b', profileId: 'p', pid: 42, mode: 'cdp', observedAtMs: Date.now(), ownership: 'managed', reason: null, executable: { name: 'chrome', family: 'chrome', version: null }, capabilities: { debugging: 'enabled', nativeObservation: 'unverified', nativeInput: 'unverified' } }, presence: { state: 'live' }, desktop: { desktop_id: 'desktop-a', generation: 7, friendly_route_label: 'Research desktop' }, activeSessionIds: ['s'], state: 'reported' } },
  sessions: { s: { id: 's', name: 'alice', profileId: 'p', browserId: 'b', createdAtMs: 100, lastActivityAtMs: 100, expiresAtMs: 0, currentTabId: 't' } },
  tabs: { t: { id: 't', targetId: 'native-target', presence: { state: 'live' }, browserId: 'b', sessionId: 's', createdAtMs: 100, url: 'https://example.test/task', taskMetadata: { taskName: 'Research task', agentName: 'Supplied label' }, lifetime: null, pendingHuman: null } },
});
assert.equal(sources.browsers[0].id, 'b');
assert.equal(sources.browsers[0].browserMode?.mode, 'cdp', 'owner mode evidence reaches the browser rail without inferring it from the family');
assert.equal(sources.browsers[0].displayAllocationId, 'desktop-a');
assert.equal(sources.browsers[0].operatorVisibleProof, undefined, 'owner inventory must not invent native viewer readiness');
assert.equal(sources.browsers[0].cdpEndpoint, undefined);
assert.deepEqual(sources.browsers[0].activeSessionIds, ['s']);
assert.equal(sources.tabs[0].targetId, 'native-target');
assert.equal(sources.tabs[0].sessionId, 's');
assert.equal(sources.tabs[0].ownerSessionId, 'alice', 'native focus routes by the exact owning lane name');
assert.equal(sources.tabs[0].title, null, 'a supplied task label is not the current page title');
assert.deepEqual(sources.tabs[0].taskMetadata, { taskName: 'Research task', agentName: 'Supplied label' });
assert.equal(sources.tabs[0].createdAtMs, 100, 'Properties preserves owner creation time independently of descriptive metadata');
assert.deepEqual(sources.tabs[0].profileProperties, { id: 'p', name: 'My retained browser', kind: 'named' });
assert.equal(sources.browsers[0].displayName, 'My retained browser');
assert.equal(sources.tabs[0].profileId, 'p');
assert.equal(sources.tabs[0].desktopId, 'desktop-a');
assert.equal(sources.tabs[0].inventoryState, 'reported', 'owner inventory must not imply native viewer readiness');
assert.equal(sources.sessions[0].agentName, 'Supplied label');
assert.deepEqual(managedWorkspaceSources(undefined), { browsers: [], sessions: [], tabs: [] });
const titled = managedWorkspaceSources({
  schemaVersion: 'agent-browser.managed-workspace.v1', source: 'managed-owner', observedAtMs: Date.now(),
  browsers: {}, sessions: {}, tabs: {
    t: { id: 't', targetId: 'native-target', presence: { state: 'live' }, browserId: 'b', sessionId: 's', createdAtMs: 100,
      url: 'data:text/html,<title>P237 installed dev inspection</title>',
      title: 'P237 installed dev inspection', taskMetadata: null, lifetime: null, pendingHuman: null },
  },
});
assert.equal(titled.tabs[0].title, 'P237 installed dev inspection', 'preserve the owner-observed title instead of exposing HTML as a tab description');
assert.equal(tabDescription(titled.tabs[0]), 'P237 installed dev inspection');
assert.equal(tabDescription({url:'data:text/html,<title>Untrusted</title>'}), 'HTML document');
assert.equal(tabDescription({url:'data:application/pdf;base64,private-payload'}), 'Data document');
assert.equal(tabDescription({url:'blob:https://example.test/private-id'}), 'Browser document');
assert.equal(tabDescription({taskLabel:'Review task',url:'data:text/html,code'}), 'Review task');
assert.equal(tabDescription({title:'Observed title',taskLabel:'Supplied task'}), 'Observed title');
assert.equal(tabDescription({}), 'Untitled tab');

const retained = {
  schemaVersion: 'agent-browser.managed-workspace.v1', source: 'managed-owner', observedAtMs: Date.now(),
  browsers: { b: { id: 'b', profileId: 'p', pid: 42, presence: { state: 'live' }, desktop: null, activeSessionIds: ['s'], state: 'reported' } },
  sessions: { s: { id: 's', name: 'alice', profileId: 'p', browserId: 'b' } },
  tabs: { t: { id: 't', targetId: 'exact-target', presence: { state: 'live' }, browserId: 'b', sessionId: 's' } },
} as any;
assert.deepEqual(managedWorkspaceViewport(retained, 'b', 't', false), { target: null, unverifiedTarget: null, confirmedAbsentTarget: null, desktopUnavailable: true, presenceUnavailable: null, useNativeViewport: true }, 'present retained tab without a desktop needs availability guidance, not missing-tab feedback');
assert.deepEqual(managedWorkspaceViewport(retained, 'b', 't', true), { target: null, unverifiedTarget: null, confirmedAbsentTarget: null, desktopUnavailable: false, presenceUnavailable: null, useNativeViewport: false }, 'an available stream remains usable for a browser without a desktop');
assert.deepEqual(managedWorkspaceViewport(retained, 'b', 'missing', false), { target: null, unverifiedTarget: null, confirmedAbsentTarget: null, desktopUnavailable: false, presenceUnavailable: null, useNativeViewport: true }, 'a missing tab without a desktop still needs missing-target guidance');
retained.browsers.b.desktop = { desktop_id: 'owned-desktop', generation: 1 };
assert.deepEqual(managedWorkspaceViewport(retained, 'b', 'target:t', true).target, { browserId: 'b', sessionName: 'alice', targetId: 'exact-target', displayAllocationId: 'owned-desktop' });
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).useNativeViewport, true, 'native desktop takes precedence over compatibility stream');
assert.equal(managedWorkspaceViewport(retained, 'b', 'missing', false).desktopUnavailable, false, 'missing selected tab remains a distinct error');
retained.sessions.s.browserId = 'peer';
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target, null, 'never route a tab through a different session owner');

retained.sessions.s.browserId = 'b';
retained.browsers.b.presence.state = 'absent';
assert.equal(managedWorkspaceSources(retained).tabs[0].presence?.state, 'absent');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target, null, 'stale selection cannot open a dead browser');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).presenceUnavailable, 'absent');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).confirmedAbsentTarget?.targetId, 'exact-target');
retained.browsers.b.presence.state = 'live';
retained.tabs.t.presence.state = 'unknown';
assert.equal(managedWorkspaceSources(retained).tabs[0].lifecycle, 'unknown');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target?.targetId, 'exact-target', 'an explicitly selected current task can request authoritative handoff proof while descriptive presence is unknown');
assert.equal(managedWorkspaceSources(retained).tabs[0].presence?.state, 'unknown', 'selection must not invent live rail evidence');
retained.browsers.b.activeSessionIds = [];
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target, null, 'unknown presence must not bypass inactive owner binding');
retained.browsers.b.activeSessionIds = ['s'];
retained.tabs.t.presence.state = 'live';
retained.observedAtMs = Date.now() - 31_000;
assert.equal(managedWorkspaceSources(retained).tabs[0].presence?.state, 'unknown', 'stale successful polls must not leave ghost tabs live');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target, null);
retained.observedAtMs = Date.now();
assert.equal(managedWorkspaceSources(retained).tabs[0].lifecycle, 'ready', 'fresh success restores exact existing target without recreation');
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true).target?.targetId, 'exact-target');
retained.browsers.b.activeSessionIds = [];
assert.equal(managedWorkspaceSources(retained, true).tabs[0].presence?.state, 'live', 'session association is independent of observed tab presence');
retained.browsers.b.activeSessionIds = ['s'];
retained.sessions.s.profileId = 'peer-profile';
assert.equal(managedWorkspaceViewport(retained, 'b', 't', true, true).target, null, 'a profile mismatch must not open an apparently live target');
console.log('Managed owner inventory dashboard adapter checks passed');

retained.sessions.s.profileId = 'p';
const staleBinding = managedWorkspaceViewport(retained, 'b', 't', false, false);
assert.equal(staleBinding.target, null, 'expired metadata cannot authorize a new selection');
assert.deepEqual(staleBinding.unverifiedTarget, { browserId: 'b', sessionName: 'alice', targetId: 'exact-target', displayAllocationId: 'owned-desktop' }, 'known stale binding permits only continuity of an existing verified view');


// Native pages opened by a person can precede their task attachment.
const { retainObservedTabLabels } = await import('../packages/dashboard/src/lib/managed-workspace.ts');
const { selectedRailTab } = await import('../packages/dashboard/src/lib/native-rail.ts');
const key = 'observed:b:hand-opened';
const observed = retainObservedTabLabels(undefined, {
  ...retained, tabs: {}, sessions: {}, observedAtMs: 1000,
  observedTabs: { [key]: { id: key, browserId:'b', targetId:'hand-opened', title:'Manual tab', url:'https://example.test/' } },
});
assert.equal(managedWorkspaceSources(observed, true).tabs[0].managedTask, false);
assert.equal(selectedRailTab(observed, 'b', key)?.targetId, 'hand-opened');
assert.equal(selectedRailTab(observed, 'peer', key), null);
const incomplete = retainObservedTabLabels(observed, {...observed,
  browsers:{ b:{ ...observed.browsers.b, presence:{state:'unknown'} } }, observedAtMs:2000, observedTabs:{} });
const remembered = managedWorkspaceSources(incomplete, true).tabs[0];
assert.equal(remembered.title,'Manual tab');
assert.equal(remembered.lastSeenAtMs,1000);
const closed = retainObservedTabLabels(incomplete, {...observed, observedAtMs:3000, observedTabs:{} });
assert.equal(managedWorkspaceSources(closed, true).tabs.length,0);
const promoted = retainObservedTabLabels(incomplete, {...observed, observedTabs:{}, tabs:{
  t:{...retained.tabs.t,targetId:'hand-opened',title:'Owned tab'} } });
assert.equal(managedWorkspaceSources(promoted, true).tabs.length,1);
assert.equal(selectedRailTab(promoted,'b',key)?.id,'t','selection follows the same target through delayed session assignment');
