import { ServiceOperationError, ServiceRequestHttpError, postServiceRequest, requireServiceRequestSuccess, requestServiceRemoteViewHandoff } from '@agent-browser/client/service-request';
import type { ServiceManagedWorkspace } from '@agent-browser/client/service-observability';
import type { DashboardWorkspaceUrlSelection } from './workspace-url-selection';
import { managedWorkspaceViewport } from './managed-workspace';

export type NativeTaskFocusTarget = {
  browserId: string;
  sessionName: string;
  targetId: string;
  displayAllocationId: string;
};

/** Reuse the viewport's exact owner join, with positive current presence for an
 * explicit inspector action. Retained identity alone cannot dispatch focus. */
export function selectedWorkspaceNativeFocus(
  workspace: ServiceManagedWorkspace | undefined,
  selection: DashboardWorkspaceUrlSelection,
  presenceCurrent: boolean,
): NativeTaskFocusTarget | null {
  if (!presenceCurrent || workspace?.schemaVersion !== 'agent-browser.managed-workspace.v1'
    || workspace.source !== 'managed-owner' || !selection.browserId || !selection.tabId) return null;
  const tab = workspace.tabs[selection.tabId.replace(/^target:/, '')];
  const browser = workspace.browsers[selection.browserId];
  const session = tab && workspace.sessions[tab.sessionId];
  if (!tab || !browser || !session || browser.presence?.state !== 'live' || tab.presence?.state !== 'live'
    || (selection.profileId && selection.profileId !== browser.profileId)
    || (selection.sessionId && selection.sessionId !== session.id && selection.sessionId !== session.name)) return null;
  const target = managedWorkspaceViewport(workspace, selection.browserId, selection.tabId, false).target;
  return target && Object.values(target).every(value => typeof value === 'string' && value.trim()) ? target : null;
}

/** Existing-task handoff preparation performs signed native focus. Its response
 * acknowledges that operation; callers must not claim observed physical focus. */
export function requestNativeTaskFocus(target: NativeTaskFocusTarget, signal?: AbortSignal) {
  return requestServiceRemoteViewHandoff({
    browserId: target.browserId, sessionName: target.sessionName,
    displayAllocationId: target.displayAllocationId, baseUrl: window.location.origin,
    serviceName: 'agent-browser-dashboard', agentName: 'operator',
    taskName: 'Select native browser task', jobTimeoutMs: 10000,
    params: { targetId: target.targetId, maximize: true, operatorFocus: true, existingDesktopSelection: true }, signal,
  });
}

/** Focus the selected managed tab independently of connecting its known desktop. */
export async function focusConnectedDesktopTab(target: NativeTaskFocusTarget, signal: AbortSignal, isCurrent: () => boolean) {
  try {
    await sendFocusRequest(target, signal);
  } catch (error) {
    // Expiry is reported before physical focus. Only renew this still-selected
    // request. A network timeout gives no evidence that input was withheld.
    const expired = (error instanceof ServiceOperationError || error instanceof ServiceRequestHttpError)
      && error.response.error === 'operator_focus_authority_unproven: signed focus request expired';
    if (!expired || signal.aborted) throw error;
    if (isCurrent()) await sendFocusRequest(target, signal);
  }
}

async function sendFocusRequest(target: NativeTaskFocusTarget, signal: AbortSignal) {
  const response = await postServiceRequest({
    baseUrl: window.location.origin, signal,
    request: {
      action: 'view_focus', browserId: target.browserId, sessionName: target.sessionName,
      serviceName: 'agent-browser-dashboard', agentName: 'operator', taskName: 'Focus selected desktop tab',
      params: { targetId: target.targetId, displayAllocationId: target.displayAllocationId,
        maximize: true, operatorFocus: true, existingDesktopSelection: true },
    },
  });
  requireServiceRequestSuccess(response);
}
