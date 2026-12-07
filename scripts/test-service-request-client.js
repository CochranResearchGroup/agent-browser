#!/usr/bin/env node

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import {
  attachServiceTabCdp,
  createServiceControllerLeaseTakeoverRequest,
  createServiceCdpAttachRequest,
  createServiceCdpDetachRequest,
  createServiceCdpFreeLaunchRequest,
  createServiceDiagnosticsRequest,
  createServiceDesktopCaptureRequest,
  createServiceDesktopEvidenceObserveRequest,
  createServiceDesktopInteractRequest,
  createServiceDesktopLocateRequest,
  createServiceDesktopPromptObserveRequest,
  createServiceEvaluateRequest,
  createServiceFileTransferRequest,
  createServiceNetworkCaptureRequest,
  createServiceProbeRequest,
  createServiceUiActionRequest,
  createServiceTabHandleRefreshRequest,
  createServiceTabHandleReleaseRequest,
  createServiceRemoteViewRouteCheckoutRequest,
  createServiceRemoteViewOpenRequest,
  createServiceRemoteViewRouteReleaseRequest,
  createServiceRoutePoolRepairRequest,
  createServiceManualSeedingAcquireRequest,
  createServiceManualSeedingCloseRequest,
  createServiceProfilePolicyMutationRequest,
  createServiceProfileTabEvictionRequest,
  createServiceBrowserContaminationReportRequest,
  createServiceBrowserRetirementPlanRequest,
  createServiceBrowserRetirementApplyRequest,
  createServiceRequest,
  createServiceRequestMcpToolCall,
  createServiceTabRequest,
  createServiceTabRequestFromAccessPlan,
  createServiceViewerLeaseHeartbeatRequest,
  createServiceViewerLeaseReleaseRequest,
  createServiceViewerLeaseRequest,
  deriveServiceRemoteViewHandoffResumeIntent,
  evaluateServiceTab,
  getServiceFailureRecourse,
  getServiceTabHandle,
  getServiceTabDiagnostics,
  getServiceRemoteViewHandoffUrl,
  getServiceRemoteViewOpenOperatorVisible,
  heartbeatServiceViewerLease,
  isServiceCdpFreeActionAvailable,
  isServiceRemoteViewOpenOperatorVisibleReady,
  postServiceRequest,
  ServiceRequestHttpError,
  probeServiceTab,
  requestServiceFileTransfer,
  captureServiceNetwork,
  captureServiceDesktopFrame,
  classifyServiceControlPlaneAuthority,
  observeServiceDesktopEvidence,
  locateServiceDesktopControl,
  observeServiceDesktopPrompt,
  requestServiceUiAction,
  refreshServiceTabHandle,
  runServiceDesktopInteraction,
  runServiceUiAction,
  releaseServiceTabHandle,
  releaseServiceViewerLease,
  requireServiceTabHandle,
  requestServiceCdpAttach,
  requestServiceCdpDetach,
  requestServiceCdpFreeLaunch,
  requestServiceDiagnostics,
  requestServiceDesktopCapture,
  requestServiceDesktopEvidenceObserve,
  requestServiceDesktopInteract,
  requestServiceDesktopLocate,
  requestServiceDesktopPromptObserve,
  requestServiceEvaluate,
  requestServiceNetworkCapture,
  requestServiceProbe,
  requestServiceTabHandleRefresh,
  requestServiceTabHandleRelease,
  requestServiceRemoteViewRouteCheckout,
  requestServiceRemoteViewOpen,
  requestServiceRemoteViewHandoff,
  requestServiceRoutePoolRepair,
  requestServiceManualSeedingAcquire,
  requestServiceManualSeedingClose,
  requestServiceProfilePolicyMutation,
  requestServiceProfileTabEviction,
  requestServiceBrowserContaminationReport,
  requestServiceBrowserRetirementPlan,
  requestServiceBrowserRetirementApply,
  requestServiceTab,
  requestServiceTabFromAccessPlan,
  requestServiceViewerLease,
  requireServiceRemoteViewOpenOperatorVisible,
  requireServiceRemoteViewHandoffUrl,
  requireServiceRequestSuccess,
  summarizeServiceSharedProfileAcquisition,
  summarizeServiceRemoteViewOpenProof,
  transferServiceFiles,
  SERVICE_REQUEST_ACTIONS,
  SERVICE_REQUEST_INTEGER_FIELDS,
  SERVICE_REQUEST_STRING_FIELDS,
  summarizeServiceCdpFreeLaunchAvailability,
  ServiceOperationError,
  takeoverServiceControllerLease,
} from '../packages/client/src/service-request.js';
import { getServiceAccessPlan } from '../packages/client/src/service-observability.js';

function assertServiceRequestActionDataCoverage() {
  const schema = JSON.parse(
    readFileSync(
      new URL('../docs/dev/contracts/service-request.v1.schema.json', import.meta.url),
      'utf8',
    ),
  );
  const generatorSource = readFileSync(
    new URL('./generate-service-request-client.js', import.meta.url),
    'utf8',
  );
  const mapBody = generatorSource.match(/export interface ServiceRequestActionDataMap \{([\s\S]*?)\n\}/)?.[1];
  assert.ok(mapBody, 'ServiceRequestActionDataMap must exist in the service request generator');

  const actions = schema.properties.action.enum;
  const mappedActions = [...mapBody.matchAll(/^\s*([a-z0-9_]+):/gm)].map((match) => match[1]);
  assert.deepEqual(actions.filter((action) => !mappedActions.includes(action)), []);
  assert.deepEqual(mappedActions.filter((action) => !actions.includes(action)), []);
  for (const field of ['browserHost', 'viewStreamProvider', 'controlInputProvider']) {
    assert.ok(schema.properties[field], `canonical schema must include ${field}`);
    assert.ok(SERVICE_REQUEST_STRING_FIELDS.includes(field), `generated fields must include ${field}`);
  }
  for (const field of ['format', 'maxBytes']) {
    assert.ok(schema.properties[field], `canonical schema must include ${field}`);
  }
  assert.ok(SERVICE_REQUEST_STRING_FIELDS.includes('format'));
  assert.ok(SERVICE_REQUEST_STRING_FIELDS.includes('operationId'));
  assert.ok(SERVICE_REQUEST_INTEGER_FIELDS.includes('maxBytes'));
  assert.deepEqual(schema.properties.format.enum, ['png']);
  assert.equal(schema.properties.maxBytes.maximum, 16 * 1024 * 1024);
  const desktopResponseSchema = JSON.parse(
    readFileSync(
      new URL('../docs/dev/contracts/service-desktop-capture-response.v1.schema.json', import.meta.url),
      'utf8',
    ),
  );
  assert.deepEqual(
    desktopResponseSchema.required,
    ['ok', 'action', 'context', 'frameReceipt', 'imageBase64'],
  );
  assert.deepEqual(
    createServiceProfilePolicyMutationRequest({
      profileId: 'research-gov',
      expectedRevision: 7,
      mode: 'shared-local',
      preset: 'participant',
      clientSubjectId: 'client:fieldwork',
    }),
    {
      action: 'service_profile_policy_mutate',
      profileId: 'research-gov',
      clientSubjectId: 'client:fieldwork',
      params: {
        expectedRevision: 7,
        mode: 'shared-local',
        preset: 'participant',
      },
    },
  );
  assert.deepEqual(
    createServiceProfileTabEvictionRequest({
      authorizationId: 'profile-eviction:7',
      tabId: 'tab:stale',
    }),
    {
      action: 'service_profile_tab_evict',
      params: {
        authorizationId: 'profile-eviction:7',
        tabId: 'tab:stale',
      },
    },
  );
  assert.throws(
    () => createServiceProfilePolicyMutationRequest({
      profileId: 'research-gov',
      expectedRevision: 7,
      mode: 'restricted',
      preset: 'observer',
      targetPolicy: {},
    }),
    /targetPolicy or mode and preset/,
  );
  assert.equal(desktopResponseSchema.properties.context.$ref, 'desktop-context.v1.schema.json');
  assert.equal(desktopResponseSchema.properties.frameReceipt.$ref, 'frame-receipt.v1.schema.json');
  const desktopLocateResponseSchema = JSON.parse(
    readFileSync(
      new URL('../docs/dev/contracts/service-desktop-locate-response.v1.schema.json', import.meta.url),
      'utf8',
    ),
  );
  assert.deepEqual(
    desktopLocateResponseSchema.required,
    ['ok', 'action', 'context', 'frameReceipt', 'observation'],
  );
  assert.equal(desktopLocateResponseSchema.properties.context.$ref, 'desktop-context.v1.schema.json');
  assert.equal(desktopLocateResponseSchema.properties.frameReceipt.$ref, 'frame-receipt.v1.schema.json');
  assert.equal(desktopLocateResponseSchema.properties.observation.$ref, 'observation.v1.schema.json');
  assert.equal(desktopLocateResponseSchema.required.includes('visualizationBase64'), false);
  assert.equal(schema.properties.operationId.type, 'string');
  assert.deepEqual(schema.properties.recipe.properties.recipeId.enum, [
    'p110-pointer-keyboard-v1',
    'p110-foundation-stress-v1',
    'p131-controlled-x11-v1',
    'cloudflare-turnstile-v1',
    'hcaptcha-checkbox-v1',
  ]);
  const promptObservationSchema = JSON.parse(
    readFileSync(
      new URL('../docs/dev/contracts/prompt-observation.v1.schema.json', import.meta.url),
      'utf8',
    ),
  );
  assert.deepEqual(
    promptObservationSchema.properties.detectionStatus.enum,
    ['matched', 'not_found', 'ambiguous'],
  );
  assert.deepEqual(promptObservationSchema.properties.pageVisibility.enum, ['absent', 'present']);
  assert.equal(
    promptObservationSchema.$defs.blindnessReceipt.properties.proofClass.const,
    'repository_fixture',
  );
  assert.equal(
    promptObservationSchema.$defs.blindnessReceipt.properties.claim.const,
    'absent_from_fixture_page_inputs',
  );
  for (const field of [
    'desktopFrameSha256',
    'pageFrameSha256',
    'domManifestSha256',
    'promptSignatureSha256',
    'bindingSha256',
    'desktopPromptMatchCount',
    'pageScreenshotPromptMatchCount',
    'domPromptMatchCount',
    'correspondenceState',
  ]) {
    assert.ok(
      promptObservationSchema.$defs.blindnessReceipt.required.includes(field),
      `BlindnessReceipt must require ${field}`,
    );
  }
  const desktopPromptResponseSchema = JSON.parse(
    readFileSync(
      new URL(
        '../docs/dev/contracts/service-desktop-prompt-observe-response.v1.schema.json',
        import.meta.url,
      ),
      'utf8',
    ),
  );
  assert.deepEqual(
    desktopPromptResponseSchema.required,
    ['ok', 'action', 'context', 'frameReceipt', 'promptObservation'],
  );
  assert.equal(desktopPromptResponseSchema.properties.context.$ref, 'desktop-context.v1.schema.json');
  assert.equal(desktopPromptResponseSchema.properties.frameReceipt.$ref, 'frame-receipt.v1.schema.json');
  assert.equal(
    desktopPromptResponseSchema.properties.promptObservation.$ref,
    'prompt-observation.v1.schema.json',
  );
  assert.equal(desktopPromptResponseSchema.required.includes('visualizationBase64'), false);
  const interactionReceiptSchema = JSON.parse(
    readFileSync(
      new URL('../docs/dev/contracts/interaction-receipt.v1.schema.json', import.meta.url),
      'utf8',
    ),
  );
  assert.deepEqual(interactionReceiptSchema.properties.recipeId.enum, [
    'p110-pointer-keyboard-v1',
    'p110-foundation-stress-v1',
  ]);
  assert.deepEqual(interactionReceiptSchema.properties.replayState.enum, [
    'first_execution',
    'replayed_terminal',
  ]);
  assert.equal(
    interactionReceiptSchema.properties.entryGate.const,
    'closed_live_evidence_required',
  );
  for (const field of [
    'operationId',
    'operationRequestSha256',
    'recipeProviderId',
    'recipeProviderVersion',
    'recipeProviderCapability',
    'replayState',
    'promptDisposition',
    'humanHandoff',
    'entryGate',
    'effectKeyDigest',
    'effectKeyCount',
    'attemptedEffectKeyDigest',
    'attemptedEffectKeyCount',
    'acknowledgedEffectKeyDigest',
    'acknowledgedEffectKeyCount',
    'attemptedEventOrderSha256',
  ]) {
    assert.ok(interactionReceiptSchema.required.includes(field), `interaction receipt must require ${field}`);
  }
  assert.deepEqual(
    interactionReceiptSchema.$defs.humanHandoff.required,
    ['state', 'reason', 'handoffId', 'handoffUrl'],
  );
  assert.equal(schema.properties.args, undefined);
  assert.equal(SERVICE_REQUEST_STRING_FIELDS.includes('args'), false);
}

function createFetchRecorder(payload = { success: true, data: { jobId: 'job-1' } }) {
  const calls = [];
  const fetch = async (url, init = {}) => {
    calls.push({
      url: String(url),
      init,
      body: init.body ? JSON.parse(String(init.body)) : null,
    });
    return {
      ok: true,
      status: 200,
      json: async () => payload,
    };
  };
  return { calls, fetch };
}

function createAccessPlanToServiceRequestFetchRecorder() {
  const calls = [];
  const accessPlan = {
    selectedProfile: {
      id: 'journal-acs',
    },
    decision: {
      serviceRequest: {
        available: true,
        request: {
          serviceName: 'JournalDownloader',
          agentName: 'article-probe-agent',
          taskName: 'probeACSwebsite',
          loginId: 'acs',
          targetServiceId: 'acs',
          profileLeasePolicy: 'wait',
          action: 'tab_new',
        },
      },
    },
  };
  const fetch = async (url, init = {}) => {
    const parsed = new URL(String(url));
    calls.push({
      url: String(url),
      method: init.method || 'GET',
      body: init.body ? JSON.parse(String(init.body)) : null,
    });

    if (parsed.pathname === '/api/service/access-plan') {
      return {
        ok: true,
        status: 200,
        json: async () => ({ success: true, data: accessPlan }),
      };
    }

    if (parsed.pathname === '/api/service/request') {
      return {
        ok: true,
        status: 200,
        json: async () => ({ success: true, data: { jobId: 'job-access-plan-tab' } }),
      };
    }

    throw new Error(`Unexpected request: ${String(url)}`);
  };
  return { calls, fetch };
}

function createCdpFreeAccessPlanToServiceRequestFetchRecorder() {
  const calls = [];
  const accessPlan = {
    selectedProfile: {
      id: 'canva-default',
    },
    decision: {
      launchPosture: {
        browserBuild: 'cdp_free_headed',
        requiresCdpFree: true,
        cdpAttachmentAllowed: false,
      },
      serviceRequest: {
        available: false,
        blockedByCdpFree: true,
        requiresCdpFree: true,
        cdpAttachmentAllowed: false,
        cdpFreeAvailability: {
          applies: true,
          availableCommands: ['cdp_free_launch'],
          unsupportedCommands: ['snapshot', 'click'],
          supportedOperations: ['process_lifecycle', 'service_state'],
          unsupportedOperations: ['cdp_commands', 'dom_interaction'],
          client: {
            summaryHelper: 'summarizeServiceCdpFreeLaunchAvailability',
            predicateHelper: 'isServiceCdpFreeActionAvailable',
          },
        },
        request: {
          serviceName: 'CanvaCLI',
          agentName: 'canva-cli-agent',
          taskName: 'openCanvaWorkspace',
          loginId: 'canva',
          targetServiceId: 'canva',
          profileLeasePolicy: 'wait',
          action: 'tab_new',
          requiresCdpFree: true,
          cdpAttachmentAllowed: false,
        },
      },
    },
  };
  const fetch = async (url, init = {}) => {
    const parsed = new URL(String(url));
    calls.push({
      url: String(url),
      method: init.method || 'GET',
      body: init.body ? JSON.parse(String(init.body)) : null,
    });

    if (parsed.pathname === '/api/service/access-plan') {
      return {
        ok: true,
        status: 200,
        json: async () => ({ success: true, data: accessPlan }),
      };
    }

    if (parsed.pathname === '/api/service/request') {
      return {
        ok: true,
        status: 200,
        json: async () => ({ success: true, data: { jobId: 'job-access-plan-cdp-free' } }),
      };
    }

    throw new Error(`Unexpected request: ${String(url)}`);
  };
  return { calls, fetch };
}

async function main() {
  assertServiceRequestActionDataCoverage();

  assert.throws(
    () =>
      createServiceRequest({
        action: 'unsupported',
      }),
    /Unsupported service request action/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        params: 'not-an-object',
      }),
    /service request params must be an object/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        jobTimeoutMs: 0,
      }),
    /jobTimeoutMs must be a positive integer/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        profileLeaseWaitTimeoutMs: 0,
      }),
    /profileLeaseWaitTimeoutMs must be a positive integer/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        serviceName: 42,
      }),
    /service request serviceName must be a string/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        profileLeasePolicy: 'maybe',
      }),
    /profileLeasePolicy must be reject or wait/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'tab_new',
        displayIsolation: 'exclusive',
      }),
    /displayIsolation must be private_virtual_display, shared_display, or ambient_display/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'navigate',
        loginIds: ['acs', 42],
      }),
    /service request loginIds must be an array of strings/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'tab_new',
        allowManualAction: 'true',
      }),
    /service request allowManualAction must be a boolean/,
  );
  assert.throws(
    () =>
      createServiceRequest({
        action: 'tab_new',
        monitorRunDueSummary: 'stale',
      }),
    /service request monitorRunDueSummary must be an object/,
  );

  assert.deepEqual(
    createServiceDesktopCaptureRequest({ browserId: 'browser-rdp-1' }),
    {
      action: 'desktop_capture',
      browserId: 'browser-rdp-1',
      format: 'png',
      maxBytes: 4 * 1024 * 1024,
    },
  );
  assert.deepEqual(
    createServiceDesktopCaptureRequest({
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      format: 'png',
      maxBytes: 1024,
      serviceName: 'DesktopObserver',
    }),
    {
      action: 'desktop_capture',
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      format: 'png',
      maxBytes: 1024,
      serviceName: 'DesktopObserver',
    },
  );
  assert.throws(
    () => createServiceDesktopCaptureRequest({ browserId: '' }),
    /requires browserId/,
  );
  assert.throws(
    () => createServiceDesktopCaptureRequest({ browserId: 'browser-rdp-1', format: 'jpeg' }),
    /format must be png/,
  );
  assert.throws(
    () => createServiceDesktopCaptureRequest({ browserId: 'browser-rdp-1', maxBytes: 0 }),
    /maxBytes must be a positive integer/,
  );
  assert.throws(
    () => createServiceDesktopCaptureRequest({ browserId: 'browser-rdp-1', maxBytes: 16 * 1024 * 1024 + 1 }),
    /maxBytes must not exceed 16777216/,
  );
  assert.throws(
    () => createServiceRequest({ action: 'desktop_capture', format: 'png', maxBytes: 1024 }),
    /desktop_capture requires browserId/,
  );
  assert.throws(
    () => createServiceRequest({ action: 'desktop_capture', browserId: 'browser-rdp-1', format: 'jpeg', maxBytes: 1024 }),
    /desktop_capture format must be png/,
  );
  assert.throws(
    () => createServiceRequest({ action: 'desktop_capture', browserId: 'browser-rdp-1', format: 'png', maxBytes: 16 * 1024 * 1024 + 1 }),
    /desktop_capture maxBytes must not exceed 16777216/,
  );

  assert.deepEqual(
    createServiceDesktopLocateRequest({
      browserId: 'browser-rdp-1',
      locatorId: 'p110-control-v1',
    }),
    {
      action: 'desktop_locate',
      browserId: 'browser-rdp-1',
      locator: {
        locatorId: 'p110-control-v1',
        maxCandidates: 8,
      },
      includeVisualization: false,
    },
  );
  assert.deepEqual(
    createServiceDesktopLocateRequest({
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      locatorId: 'p110-control-v1',
      maxCandidates: 3,
      includeVisualization: true,
      serviceName: 'DesktopObserver',
    }),
    {
      action: 'desktop_locate',
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      locator: {
        locatorId: 'p110-control-v1',
        maxCandidates: 3,
      },
      includeVisualization: true,
      serviceName: 'DesktopObserver',
    },
  );
  for (const input of [
    { locatorId: 'p110-control-v1' },
    { browserId: 'browser-rdp-1', locatorId: '' },
    { browserId: 'browser-rdp-1', locatorId: 'p110-control-v1', maxCandidates: 0 },
    { browserId: 'browser-rdp-1', locatorId: 'p110-control-v1', maxCandidates: 33 },
    { browserId: 'browser-rdp-1', locatorId: 'p110-control-v1', includeVisualization: 'yes' },
  ]) {
    assert.throws(
      () => createServiceDesktopLocateRequest(input),
      /desktop locate request/,
    );
  }
  for (const forbidden of [
    'imageBase64',
    'frameId',
    'contextId',
    'x',
    'threshold',
    'templatePath',
  ]) {
    assert.throws(
      () => createServiceDesktopLocateRequest({
        browserId: 'browser-rdp-1',
        locatorId: 'p110-control-v1',
        [forbidden]: forbidden,
      }),
      /does not accept/,
    );
  }

  for (const invoke of [requestServiceDesktopCapture, captureServiceDesktopFrame]) {
    const recorder = createFetchRecorder({
      success: true,
      data: {
        context: { contextId: 'context-1' },
        frameReceipt: { frameId: 'frame-1' },
        imageBase64: 'iVBORw0KGgo=',
      },
    });
    await invoke({
      baseUrl: 'http://127.0.0.1:9222',
      fetch: recorder.fetch,
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      maxBytes: 2048,
    });
    assert.equal(recorder.calls.length, 1);
    assert.equal(recorder.calls[0].url, 'http://127.0.0.1:9222/api/service/request');
    assert.deepEqual(recorder.calls[0].body, {
      action: 'desktop_capture',
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      format: 'png',
      maxBytes: 2048,
    });
  }

  for (const invoke of [requestServiceDesktopLocate, locateServiceDesktopControl]) {
    const recorder = createFetchRecorder({
      success: true,
      data: {
        ok: true,
        action: 'desktop_locate',
        context: { contextId: 'context-1' },
        frameReceipt: { frameId: 'frame-1' },
        observation: { observationId: 'observation-1', status: 'matched' },
      },
    });
    await invoke({
      baseUrl: 'http://127.0.0.1:9222',
      fetch: recorder.fetch,
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      locatorId: 'p110-control-v1',
      maxCandidates: 3,
      includeVisualization: true,
    });
    assert.equal(recorder.calls.length, 1);
    assert.deepEqual(recorder.calls[0].body, {
      action: 'desktop_locate',
      browserId: 'browser-rdp-1',
      sessionName: 'rdp-1',
      locator: {
        locatorId: 'p110-control-v1',
        maxCandidates: 3,
      },
      includeVisualization: true,
    });
  }

  const desktopEvidenceRequest = createServiceDesktopEvidenceObserveRequest({
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    episodeId: 'episode-1',
    evidenceSurface: 'stacking_or_occlusion',
    includeFrame: true,
    serviceName: 'DesktopEvidence',
    agentName: 'fixture-agent',
    taskName: 'inspect-stacking',
    jobTimeoutMs: 30_000,
  });
  assert.deepEqual(desktopEvidenceRequest, {
    action: 'desktop_evidence_observe',
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    episodeId: 'episode-1',
    evidenceSurface: 'stacking_or_occlusion',
    includeFrame: true,
    serviceName: 'DesktopEvidence',
    agentName: 'fixture-agent',
    taskName: 'inspect-stacking',
    jobTimeoutMs: 30_000,
  });
  const passkeyEvidenceRequest = createServiceDesktopEvidenceObserveRequest({
    browserId: 'browser-rdp-1',
    episodeId: 'episode-2',
    evidenceSurface: 'passkey_chooser',
    serviceTabHandle: {
      browserId: 'browser-rdp-1',
      tabId: 'tab-1',
      targetId: 'target-1',
      valid: true,
    },
    uiAction: {
      maxActions: 1,
      steps: [{ type: 'click', selector: '#show-passkeys' }],
    },
    serviceName: 'DesktopEvidence',
    agentName: 'fixture-agent',
    taskName: 'inspect-passkey',
  });
  assert.equal(passkeyEvidenceRequest.evidenceSurface, 'passkey_chooser');
  assert.equal(passkeyEvidenceRequest.uiAction.steps.length, 1);
  const { action: _passkeyAction, ...passkeyEvidenceOptions } = passkeyEvidenceRequest;
  assert.throws(
    () => createServiceDesktopEvidenceObserveRequest({
      ...passkeyEvidenceOptions,
      uiAction: { steps: [{ type: 'click', selector: '#one' }, { type: 'click', selector: '#two' }] },
    }),
    /exactly one step/,
  );
  for (const forbidden of ['params', 'displayName', 'routeId', 'windowId', 'coordinates', 'providerUrl']) {
    assert.throws(
      () => createServiceDesktopEvidenceObserveRequest({
        browserId: 'browser-rdp-1',
        episodeId: 'episode-1',
        evidenceSurface: 'stacking_or_occlusion',
        serviceName: 'DesktopEvidence',
        agentName: 'fixture-agent',
        taskName: 'inspect-stacking',
        [forbidden]: forbidden === 'params' || forbidden === 'coordinates' ? {} : forbidden,
      }),
      /does not accept/,
    );
  }
  for (const invoke of [requestServiceDesktopEvidenceObserve, observeServiceDesktopEvidence]) {
    const recorder = createFetchRecorder({
      success: true,
      data: {
        ok: true,
        action: 'desktop_evidence_observe',
        evidenceSurface: 'stacking_or_occlusion',
        episode: { outcome: 'desktop' },
        context: { contextId: 'context-1' },
        frameReceipt: { frameId: 'frame-1' },
      },
    });
    await invoke({
      baseUrl: 'http://127.0.0.1:9222',
      fetch: recorder.fetch,
      browserId: 'browser-rdp-1',
      episodeId: 'episode-1',
      evidenceSurface: 'stacking_or_occlusion',
      serviceName: 'DesktopEvidence',
      agentName: 'fixture-agent',
      taskName: 'inspect-stacking',
    });
    assert.deepEqual(recorder.calls[0].body, {
      action: 'desktop_evidence_observe',
      browserId: 'browser-rdp-1',
      episodeId: 'episode-1',
      evidenceSurface: 'stacking_or_occlusion',
      includeFrame: false,
      serviceName: 'DesktopEvidence',
      agentName: 'fixture-agent',
      taskName: 'inspect-stacking',
    });
  }

  const desktopInteractRequest = createServiceDesktopInteractRequest({
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    controllerLeaseId: 'viewer:route:fixture-agent:opaque',
    operationId: 'operation-1',
    recipeId: 'p110-pointer-keyboard-v1',
    serviceName: 'DesktopInteractor',
    agentName: 'fixture-agent',
    taskName: 'verify-synthetic-control',
    jobTimeoutMs: 30_000,
  });
  assert.deepEqual(desktopInteractRequest, {
    action: 'desktop_interact',
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    controllerLeaseId: 'viewer:route:fixture-agent:opaque',
    operationId: 'operation-1',
    recipe: { recipeId: 'p110-pointer-keyboard-v1' },
    serviceName: 'DesktopInteractor',
    agentName: 'fixture-agent',
    taskName: 'verify-synthetic-control',
    jobTimeoutMs: 30_000,
  });
  for (const input of [
    {},
    { browserId: 'browser-rdp-1' },
    {
      browserId: 'browser-rdp-1',
      controllerLeaseId: 'lease-1',
      operationId: 'operation-1',
      recipeId: 'p110-pointer-keyboard-v1',
      serviceName: 'DesktopInteractor',
      agentName: 'fixture-agent',
    },
  ]) {
    assert.throws(() => createServiceDesktopInteractRequest(input), /desktop interact request/);
  }
  for (const forbidden of ['params', 'text', 'x', 'motionSeed', 'imageBase64', 'routeId']) {
    assert.throws(
      () => createServiceDesktopInteractRequest({
        browserId: 'browser-rdp-1',
        controllerLeaseId: 'lease-1',
        operationId: 'operation-1',
        recipeId: 'p110-pointer-keyboard-v1',
        serviceName: 'DesktopInteractor',
        agentName: 'fixture-agent',
        taskName: 'verify-synthetic-control',
        [forbidden]: forbidden === 'params' ? {} : forbidden,
      }),
      /does not accept/,
    );
  }

  for (const invoke of [requestServiceDesktopInteract, runServiceDesktopInteraction]) {
    const recorder = createFetchRecorder({
      success: true,
      data: {
        ok: false,
        action: 'desktop_interact',
        interactionReceipt: { effectState: 'no_effect' },
      },
    });
    await invoke({
      baseUrl: 'http://127.0.0.1:9222',
      fetch: recorder.fetch,
      browserId: 'browser-rdp-1',
      controllerLeaseId: 'lease-1',
      operationId: 'operation-stress-1',
      recipeId: 'p110-foundation-stress-v1',
      serviceName: 'DesktopInteractor',
      agentName: 'fixture-agent',
      taskName: 'verify-synthetic-control',
    });
    assert.deepEqual(recorder.calls[0].body, {
      action: 'desktop_interact',
      browserId: 'browser-rdp-1',
      controllerLeaseId: 'lease-1',
      operationId: 'operation-stress-1',
      recipe: { recipeId: 'p110-foundation-stress-v1' },
      serviceName: 'DesktopInteractor',
      agentName: 'fixture-agent',
      taskName: 'verify-synthetic-control',
    });
  }

  const desktopPromptObserveRequest = createServiceDesktopPromptObserveRequest({
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    promptProfileId: 'p110-external-prompt-v1',
    includeVisualization: true,
    serviceName: 'DesktopPromptObserver',
    agentName: 'fixture-agent',
    taskName: 'observe-synthetic-prompt',
    jobTimeoutMs: 30_000,
  });
  assert.deepEqual(desktopPromptObserveRequest, {
    action: 'desktop_prompt_observe',
    browserId: 'browser-rdp-1',
    sessionName: 'rdp-1',
    promptProfileId: 'p110-external-prompt-v1',
    includeVisualization: true,
    serviceName: 'DesktopPromptObserver',
    agentName: 'fixture-agent',
    taskName: 'observe-synthetic-prompt',
    jobTimeoutMs: 30_000,
  });
  for (const forbidden of ['params', 'locator', 'promptText', 'imageBase64', 'routeId']) {
    assert.throws(
      () => createServiceDesktopPromptObserveRequest({
        browserId: 'browser-rdp-1',
        promptProfileId: 'p110-external-prompt-v1',
        serviceName: 'DesktopPromptObserver',
        agentName: 'fixture-agent',
        taskName: 'observe-synthetic-prompt',
        [forbidden]: forbidden === 'params' || forbidden === 'locator' ? {} : forbidden,
      }),
      /does not accept/,
    );
  }

  for (const invoke of [requestServiceDesktopPromptObserve, observeServiceDesktopPrompt]) {
    const recorder = createFetchRecorder({
      success: true,
      data: {
        ok: true,
        action: 'desktop_prompt_observe',
        context: { contextId: 'context-1' },
        frameReceipt: { frameId: 'frame-1' },
        promptObservation: {
          observationId: 'prompt-observation-1',
          detectionStatus: 'matched',
          pageVisibility: 'absent',
          classification: 'browser_external',
          handlingOutcome: 'actionable_observation',
        },
      },
    });
    await invoke({
      baseUrl: 'http://127.0.0.1:9222',
      fetch: recorder.fetch,
      browserId: 'browser-rdp-1',
      promptProfileId: 'p110-external-prompt-v1',
      serviceName: 'DesktopPromptObserver',
      agentName: 'fixture-agent',
      taskName: 'observe-synthetic-prompt',
    });
    assert.deepEqual(recorder.calls[0].body, {
      action: 'desktop_prompt_observe',
      browserId: 'browser-rdp-1',
      promptProfileId: 'p110-external-prompt-v1',
      includeVisualization: false,
      serviceName: 'DesktopPromptObserver',
      agentName: 'fixture-agent',
      taskName: 'observe-synthetic-prompt',
    });
  }

  const request = createServiceRequest({
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    siteId: 'acs',
    loginIds: ['acs', 'google'],
    profile: 'journal-acs',
    action: 'navigate',
    displayIsolation: 'private_virtual_display',
    params: {
      url: 'https://example.com',
      waitUntil: 'load',
    },
    jobTimeoutMs: 30_000,
    profileLeasePolicy: 'wait',
    profileLeaseWaitTimeoutMs: 5_000,
    monitorRunDueSummary: {
      targetServiceIds: ['acs'],
      matched: 1,
      expiredTargetServiceIds: [],
      unverifiedTargetServiceIds: [],
      failed: false,
      recommendedAction: 'use_selected_profile',
    },
  });
  assert.deepEqual(request, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    siteId: 'acs',
    loginIds: ['acs', 'google'],
    profile: 'journal-acs',
    action: 'navigate',
    displayIsolation: 'private_virtual_display',
    params: {
      url: 'https://example.com',
      waitUntil: 'load',
    },
    jobTimeoutMs: 30_000,
    profileLeasePolicy: 'wait',
    profileLeaseWaitTimeoutMs: 5_000,
    monitorRunDueSummary: {
      targetServiceIds: ['acs'],
      matched: 1,
      expiredTargetServiceIds: [],
      unverifiedTargetServiceIds: [],
      failed: false,
      recommendedAction: 'use_selected_profile',
    },
  });

  const cdpFreeLaunchRequest = createServiceRequest({
    serviceName: 'CanvaCLI',
    agentName: 'canva-cli-agent',
    taskName: 'openCanvaWorkspace',
    loginId: 'canva',
    targetServiceId: 'canva',
    action: 'cdp_free_launch',
    requiresCdpFree: true,
    cdpAttachmentAllowed: false,
    params: {
      url: 'https://www.canva.com/',
    },
    jobTimeoutMs: 30_000,
  });
  assert.deepEqual(cdpFreeLaunchRequest, {
    serviceName: 'CanvaCLI',
    agentName: 'canva-cli-agent',
    taskName: 'openCanvaWorkspace',
    loginId: 'canva',
    targetServiceId: 'canva',
    action: 'cdp_free_launch',
    requiresCdpFree: true,
    cdpAttachmentAllowed: false,
    params: {
      url: 'https://www.canva.com/',
    },
    jobTimeoutMs: 30_000,
  });

  const mcpToolCall = createServiceRequestMcpToolCall(request);
  assert.deepEqual(mcpToolCall, {
    name: 'service_request',
    arguments: request,
  });

  const tabRequest = createServiceTabRequest({
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    loginId: 'acs',
    targetServiceId: 'acs',
    url: 'https://example.com/articles',
    params: {
      waitUntil: 'domcontentloaded',
    },
    jobTimeoutMs: 45_000,
  });
  assert.deepEqual(tabRequest, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    loginId: 'acs',
    targetServiceId: 'acs',
    action: 'tab_new',
    params: {
      waitUntil: 'domcontentloaded',
      url: 'https://example.com/articles',
    },
    jobTimeoutMs: 45_000,
  });
  assert.throws(
    () =>
      createServiceTabRequest({
        url: 'https://example.com/route-bound',
        params: { routePoolEntryId: 'guacamole-rdp-b' },
      }),
    /use requestServiceRemoteViewOpen\(\) to acquire the route and serviceTabHandle/,
  );
  const accessPlan = {
    decision: {
      serviceRequest: {
        request: {
          serviceName: 'JournalDownloader',
          agentName: 'article-probe-agent',
          taskName: 'plannedProbeACSwebsite',
          targetServiceIds: ['acs'],
          profileLeasePolicy: 'wait',
          action: 'tab_new',
          params: {
            browserHost: 'remote_headed',
            displayIsolation: 'private_virtual_display',
          },
        },
      },
    },
  };
  const manualSeedingAccessPlan = {
    readinessSummary: {
      manualSeedingRequired: true,
    },
    seedingHandoff: {
      command: 'agent-browser --runtime-profile google-work runtime login https://accounts.google.com',
    },
    decision: {
      manualSeedingRequired: true,
      serviceRequest: {
        available: false,
        blockedByManualAction: true,
        request: {
          serviceName: 'JournalDownloader',
          agentName: 'article-probe-agent',
          taskName: 'seedThenProbeGoogle',
          targetServiceIds: ['google'],
          profileLeasePolicy: 'wait',
          action: 'tab_new',
          blockedByManualAction: true,
          manualSeedingRequired: true,
        },
      },
    },
  };
  const cdpFreeAccessPlan = {
    decision: {
      launchPosture: {
        requiresCdpFree: true,
        cdpAttachmentAllowed: false,
      },
      serviceRequest: {
        available: false,
        blockedByCdpFree: true,
        requiresCdpFree: true,
        cdpAttachmentAllowed: false,
        request: {
          serviceName: 'CanvaCLI',
          agentName: 'article-probe-agent',
          taskName: 'openCanva',
          targetServiceIds: ['canva'],
          profileLeasePolicy: 'wait',
          action: 'tab_new',
          requiresCdpFree: true,
          cdpAttachmentAllowed: false,
        },
      },
    },
  };
  const sharedProfileAccessPlan = {
    decision: {
      profileReuse: {
        recommendedAction: 'reuse_existing_browser',
        profileProcessPolicy: 'exclusive_process',
        clientSharingPolicy: 'shared_browser_tabs',
        defaultAcquisition: 'tab_new',
        duplicateProcessPolicy: 'reject_duplicate_process',
        selectedProfileId: 'last30days-facebook',
        sharedAcquisition: {
          policy: 'shared_browser_tabs',
          mode: 'tab_new',
          browserId: 'browser-shared',
          sessionName: 'shared-session',
          requiresRouteHints: true,
          routeHintFields: ['browserId', 'sessionName'],
          duplicateProcessPolicy: 'reject_duplicate_process',
        },
      },
      serviceRequest: {
        request: {
          serviceName: 'AuraCall',
          agentName: 'auracall-agent',
          taskName: 'openSharedTab',
          targetServiceIds: ['chatgpt'],
          runtimeProfile: 'last30days-facebook',
          profileId: 'last30days-facebook',
          profileLeasePolicy: 'wait',
          browserId: 'browser-shared',
          sessionName: 'shared-session',
          action: 'tab_new',
        },
      },
    },
  };
  assert.deepEqual(
    createServiceTabRequestFromAccessPlan(accessPlan, {
      monitorRunDueSummary: {
        targetServiceIds: ['acs'],
        matched: 1,
        expiredTargetServiceIds: [],
        unverifiedTargetServiceIds: [],
        failed: false,
        recommendedAction: 'use_selected_profile',
      },
      url: 'https://example.com/planned',
      jobTimeoutMs: 60_000,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'plannedProbeACSwebsite',
      targetServiceIds: ['acs'],
      profileLeasePolicy: 'wait',
      action: 'tab_new',
      monitorRunDueSummary: {
        targetServiceIds: ['acs'],
        matched: 1,
        expiredTargetServiceIds: [],
        unverifiedTargetServiceIds: [],
        failed: false,
        recommendedAction: 'use_selected_profile',
      },
      params: {
        browserHost: 'remote_headed',
        displayIsolation: 'private_virtual_display',
        url: 'https://example.com/planned',
      },
      jobTimeoutMs: 60_000,
    },
  );
  assert.deepEqual(
    createServiceTabRequestFromAccessPlan(sharedProfileAccessPlan, {
      url: 'https://chatgpt.com/',
    }),
    {
      serviceName: 'AuraCall',
      agentName: 'auracall-agent',
      taskName: 'openSharedTab',
      targetServiceIds: ['chatgpt'],
      runtimeProfile: 'last30days-facebook',
      profileId: 'last30days-facebook',
      profileLeasePolicy: 'wait',
      browserId: 'browser-shared',
      sessionName: 'shared-session',
      action: 'tab_new',
      params: {
        url: 'https://chatgpt.com/',
      },
    },
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(sharedProfileAccessPlan, {
        browserId: 'browser-override',
        sessionName: 'override-session',
        url: 'https://chatgpt.com/',
      }),
    /browserId contradicts the access-plan route/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan({
        decision: {
          serviceRequest: {
            available: false,
            acquisitionBlocker: 'lifecycle_owner_blocks_replacement',
            request: null,
          },
        },
      }),
    /service request is unavailable: lifecycle_owner_blocks_replacement/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan({
        decision: {
          profileReuse: {
            recommendedAction: 'reuse_existing_browser',
            sharedAcquisition: {
              mode: 'tab_new',
              browserId: 'browser-shared',
              sessionName: 'shared-session',
            },
          },
          serviceRequest: {
            available: true,
            request: {
              action: 'tab_new',
              browserId: 'browser-shared',
            },
          },
        },
      }),
    /sessionName contradicts shared acquisition/,
  );
  assert.deepEqual(summarizeServiceSharedProfileAcquisition(sharedProfileAccessPlan), {
    available: true,
    recommendedAction: 'reuse_existing_browser',
    acquisitionMode: 'tab_new',
    requestedProfile: 'last30days-facebook',
    plannedProfile: 'last30days-facebook',
    runtimeProfile: 'last30days-facebook',
    profileId: 'last30days-facebook',
    browserId: 'browser-shared',
    sessionName: 'shared-session',
    tabId: null,
    targetId: null,
    browserReused: true,
    tabOpened: null,
    profileProcessPolicy: 'exclusive_process',
    clientSharingPolicy: 'shared_browser_tabs',
    duplicateProcessPolicy: 'reject_duplicate_process',
    requiresRouteHints: true,
    routeHintFields: ['browserId', 'sessionName'],
    serviceTabHandle: null,
    summary:
      'shared_profile_acquisition available=true mode=tab_new requestedProfile=last30days-facebook plannedProfile=last30days-facebook browser=browser-shared session=shared-session tab=missing duplicateProcessPolicy=reject_duplicate_process routeHints=true',
  });
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(manualSeedingAccessPlan, {
        url: 'https://accounts.google.com',
      }),
    /requires manual profile seeding.*agent-browser --runtime-profile google-work runtime login https:\/\/accounts.google.com/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(cdpFreeAccessPlan, {
        url: 'https://www.canva.com/',
      }),
    /requires CDP-free browser operation.*createServiceCdpFreeLaunchRequest/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(accessPlan, {
        monitorRunDueSummary: {
          targetServiceIds: ['acs'],
          matched: 1,
          expiredTargetServiceIds: ['acs'],
          unverifiedTargetServiceIds: [],
          failed: true,
          recommendedAction: 'probe_target_auth_or_reseed_if_needed',
        },
        url: 'https://example.com/planned',
      }),
    /expired profile freshness before tab request: acs/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(accessPlan, {
        monitorRunDueSummary: {
          targetServiceIds: ['acs'],
          matched: 1,
          expiredTargetServiceIds: [],
          unverifiedTargetServiceIds: ['acs'],
          failed: true,
          recommendedAction: 'verify_or_seed_profile_before_authenticated_work',
        },
        url: 'https://example.com/planned',
      }),
    /could not verify profile freshness before tab request: acs/,
  );
  assert.throws(
    () =>
      createServiceTabRequestFromAccessPlan(accessPlan, {
        monitorRunDueSummary: {
          targetServiceIds: ['acs'],
          matched: 0,
          expiredTargetServiceIds: [],
          unverifiedTargetServiceIds: [],
          failed: false,
          recommendedAction: 'inspect_monitor_results',
        },
        url: 'https://example.com/planned',
      }),
    /requires inspection before tab request: inspect_monitor_results/,
  );
  assert.deepEqual(
    createServiceTabRequestFromAccessPlan(accessPlan, {
      allowMonitorFreshnessRisk: true,
      monitorRunDueSummary: {
        targetServiceIds: ['acs'],
        matched: 1,
        expiredTargetServiceIds: ['acs'],
        unverifiedTargetServiceIds: [],
        failed: true,
        recommendedAction: 'probe_target_auth_or_reseed_if_needed',
      },
      url: 'https://example.com/planned',
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'plannedProbeACSwebsite',
      targetServiceIds: ['acs'],
      profileLeasePolicy: 'wait',
      action: 'tab_new',
      allowMonitorFreshnessRisk: true,
      monitorRunDueSummary: {
        targetServiceIds: ['acs'],
        matched: 1,
        expiredTargetServiceIds: ['acs'],
        unverifiedTargetServiceIds: [],
        failed: true,
        recommendedAction: 'probe_target_auth_or_reseed_if_needed',
      },
      params: {
        browserHost: 'remote_headed',
        displayIsolation: 'private_virtual_display',
        url: 'https://example.com/planned',
      },
    },
  );
  assert.deepEqual(
    createServiceCdpFreeLaunchRequest({
      accessPlan: cdpFreeAccessPlan,
      url: 'https://www.canva.com/',
      jobTimeoutMs: 60_000,
    }),
    {
      serviceName: 'CanvaCLI',
      agentName: 'article-probe-agent',
      taskName: 'openCanva',
      targetServiceIds: ['canva'],
      profileLeasePolicy: 'wait',
      requiresCdpFree: true,
      cdpAttachmentAllowed: false,
      action: 'cdp_free_launch',
      url: 'https://www.canva.com/',
      params: {
        url: 'https://www.canva.com/',
      },
      jobTimeoutMs: 60_000,
    },
  );
  assert.throws(
    () =>
      createServiceCdpFreeLaunchRequest({
        accessPlan,
        url: 'https://example.com/',
      }),
    /does not require CDP-free browser operation/,
  );
  assert.deepEqual(
    createServiceCdpFreeLaunchRequest({
      accessPlan: cdpFreeAccessPlan,
      allowMonitorFreshnessRisk: true,
      monitorRunDueSummary: {
        targetServiceIds: ['canva'],
        matched: 1,
        expiredTargetServiceIds: [],
        unverifiedTargetServiceIds: ['canva'],
        failed: true,
        recommendedAction: 'verify_or_seed_profile_before_authenticated_work',
      },
      url: 'https://www.canva.com/',
    }).monitorRunDueSummary,
    {
      targetServiceIds: ['canva'],
      matched: 1,
      expiredTargetServiceIds: [],
      unverifiedTargetServiceIds: ['canva'],
      failed: true,
      recommendedAction: 'verify_or_seed_profile_before_authenticated_work',
    },
  );
  assert.throws(
    () =>
      createServiceCdpFreeLaunchRequest({
        accessPlan: cdpFreeAccessPlan,
        monitorRunDueSummary: {
          targetServiceIds: ['canva'],
          matched: 1,
          expiredTargetServiceIds: [],
          unverifiedTargetServiceIds: ['canva'],
          failed: true,
          recommendedAction: 'verify_or_seed_profile_before_authenticated_work',
        },
        url: 'https://www.canva.com/',
      }),
    /could not verify profile freshness before CDP-free launch: canva/,
  );
  assert.deepEqual(
    createServiceTabRequestFromAccessPlan(manualSeedingAccessPlan, {
      allowManualAction: true,
      url: 'https://accounts.google.com',
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'seedThenProbeGoogle',
      targetServiceIds: ['google'],
      profileLeasePolicy: 'wait',
      action: 'tab_new',
      blockedByManualAction: true,
      manualSeedingRequired: true,
      allowManualAction: true,
      params: {
        url: 'https://accounts.google.com',
      },
    },
  );
  assert.deepEqual(
    createServiceTabRequest({
      accessPlan,
      taskName: 'overrideTask',
      url: 'https://example.com/override',
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'overrideTask',
      targetServiceIds: ['acs'],
      profileLeasePolicy: 'wait',
      action: 'tab_new',
      params: {
        browserHost: 'remote_headed',
        displayIsolation: 'private_virtual_display',
        url: 'https://example.com/override',
      },
    },
  );
  assert.throws(
    () =>
      createServiceTabRequest({
        accessPlan: {
          decision: {
            serviceRequest: {
              request: {
                action: 'navigate',
              },
            },
          },
        },
      }),
    /serviceRequest.request action must be tab_new/,
  );

  const postRecorder = createFetchRecorder({ success: true, data: { jobId: 'job-post' } });
  const postResponse = await postServiceRequest({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: postRecorder.fetch,
    profileCapability: 'private-profile-capability',
    request,
  });
  assert.deepEqual(postResponse, { success: true, data: { jobId: 'job-post' } });
  assert.equal(postRecorder.calls.length, 1);
  assert.equal(postRecorder.calls[0].url, 'http://127.0.0.1:4849/api/service/request');
  assert.equal(postRecorder.calls[0].init.method, 'POST');
  assert.deepEqual(postRecorder.calls[0].init.headers, {
    'content-type': 'application/json',
    authorization: 'Bearer private-profile-capability',
  });
  assert.deepEqual(postRecorder.calls[0].body, request);

  const routeConflictFailure = {
    schemaVersion: 'agent-browser.service-failure-recourse.v1',
    code: 'service_access_plan_route_browser_conflict',
    axis: 'profile_lease',
    phase: 'launch_admission',
    effectState: 'no_effect',
    retryDisposition: 'refresh_access_plan',
    recommendedAction: 'refresh_access_plan_and_use_exact_route',
    reuseAllowed: false,
    safeNextActions: ['refresh_access_plan', 'submit_exact_planned_route'],
    hardStops: ['blind_retry', 'launch_duplicate_profile_lane'],
  };
  await assert.rejects(
    postServiceRequest({
      baseUrl: 'http://127.0.0.1:4849',
      request,
      fetch: async () => ({
        ok: false,
        status: 400,
        json: async () => ({
          success: false,
          error: routeConflictFailure.code,
          failure: routeConflictFailure,
        }),
      }),
    }),
    (error) => {
      assert.ok(error instanceof ServiceRequestHttpError);
      assert.equal(error.status, 400);
      assert.equal(error.code, routeConflictFailure.code);
      assert.deepEqual(error.failure, routeConflictFailure);
      assert.equal(error.response.success, false);
      return true;
    },
  );

  const viewportFailure = {
    id: 'viewport-job-1',
    success: false,
    error: 'service_state_lock_timeout: process mutation lock',
    failure: {
      schemaVersion: 'agent-browser.service-failure-recourse.v1',
      code: 'service_state_lock_timeout',
      axis: 'service_state',
      phase: 'process_mutex_wait',
      effectState: 'effect_uncertain',
      retryDisposition: 'inspect_before_retry',
      recommendedAction: 'inspect_job_and_refresh_plan',
      reuseAllowed: false,
      jobId: 'viewport-job-1',
      safeNextActions: ['inspect_service_job', 'inspect_service_trace', 'refresh_access_plan'],
      hardStops: ['blind_retry', 'launch_duplicate_profile_lane'],
    },
  };
  assert.deepEqual(getServiceFailureRecourse(viewportFailure), viewportFailure.failure);
  assert.throws(
    () => requireServiceRequestSuccess(viewportFailure),
    (error) =>
      error instanceof ServiceOperationError &&
      error.failure?.effectState === 'effect_uncertain' &&
      error.failure?.retryDisposition === 'inspect_before_retry' &&
      error.response === viewportFailure,
  );

  const tabHandle = {
    browserId: 'session:acs',
    sessionName: 'acs',
    tabId: 'target:target-1',
    targetId: 'target-1',
    url: 'https://example.com/new',
    title: 'Example',
    profileId: 'acs-work',
    profileOrigin: 'agent_browser_owned',
    leaseId: 'acs',
    leaseState: 'shared',
    cleanupPolicy: 'close_tabs',
    leaseHeartbeatExpected: true,
    ownerSessionId: 'acs',
    jobId: 'job-tab',
    traceFilter: {
      browserId: 'session:acs',
      profileId: 'acs-work',
      sessionId: 'acs',
    },
    valid: true,
    staleReason: null,
  };
  const tabRecorder = createFetchRecorder({
    success: true,
    data: { jobId: 'job-tab', serviceTabHandle: tabHandle },
  });
  const tabResponse = await requestServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: tabRecorder.fetch,
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    siteId: 'acs',
    loginId: 'acs',
    targetServiceId: 'acs',
    url: 'https://example.com/new',
  });
  assert.deepEqual(tabResponse, { success: true, data: { jobId: 'job-tab', serviceTabHandle: tabHandle } });
  assert.deepEqual(getServiceTabHandle(tabResponse), tabHandle);
  assert.deepEqual(requireServiceTabHandle(tabResponse), tabHandle);
  assert.deepEqual(getServiceTabHandle(tabResponse.data), tabHandle);
  assert.deepEqual(
    {
      browserId: requireServiceTabHandle(tabResponse).browserId,
      tabId: requireServiceTabHandle(tabResponse).tabId,
      targetId: requireServiceTabHandle(tabResponse).targetId,
      profileId: requireServiceTabHandle(tabResponse).profileId,
    },
    {
      browserId: 'session:acs',
      tabId: 'target:target-1',
      targetId: 'target-1',
      profileId: 'acs-work',
    },
  );
  assert.throws(
    () =>
      requireServiceTabHandle({
        success: true,
        data: {
          serviceTabHandle: {
            ...tabHandle,
            valid: false,
            staleReason: 'tab_closed',
          },
        },
      }),
    /service tab handle is stale: tab_closed/,
  );
  assert.deepEqual(
    createServiceCdpAttachRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      cdpAttachmentAllowed: true,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'cdp_attach',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      cdpAttachmentAllowed: true,
      serviceTabHandle: tabHandle,
    },
  );
  assert.throws(
    () =>
      createServiceCdpAttachRequest({
        serviceTabHandle: tabHandle,
        cdpAttachmentAllowed: false,
      }),
    /requires cdpAttachmentAllowed=true/,
  );
  assert.throws(
    () =>
      createServiceCdpAttachRequest({
        serviceTabHandle: {
          ...tabHandle,
          valid: false,
          staleReason: 'tab_closed',
        },
        cdpAttachmentAllowed: true,
      }),
    /service tab handle is stale: tab_closed/,
  );
  assert.deepEqual(
    createServiceCdpDetachRequest({
      serviceName: 'JournalDownloader',
      serviceTabHandle: tabHandle,
    }),
    {
      serviceName: 'JournalDownloader',
      action: 'cdp_detach',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      serviceTabHandle: tabHandle,
    },
  );
  const cdpAttachRecorder = createFetchRecorder({
    success: true,
    data: {
      attached: true,
      browserId: 'session:acs',
      tabId: 'target:target-1',
      targetId: 'target-1',
      browserWebSocketUrl: 'ws://127.0.0.1:9222/devtools/browser/test',
      detachAction: 'cdp_detach',
      browserProcessPreserved: true,
    },
  });
  await requestServiceCdpAttach({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpAttachRecorder.fetch,
    serviceName: 'JournalDownloader',
    serviceTabHandle: tabHandle,
    cdpAttachmentAllowed: true,
  });
  assert.equal(cdpAttachRecorder.calls[0].body.action, 'cdp_attach');
  assert.deepEqual(cdpAttachRecorder.calls[0].body.serviceTabHandle, tabHandle);
  const cdpAttachAliasRecorder = createFetchRecorder({ success: true, data: { attached: true } });
  await attachServiceTabCdp({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpAttachAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    cdpAttachmentAllowed: true,
  });
  assert.equal(cdpAttachAliasRecorder.calls[0].body.action, 'cdp_attach');
  const cdpDetachRecorder = createFetchRecorder({
    success: true,
    data: {
      detached: true,
      browserProcessPreserved: true,
      closeBrowserOnDetach: false,
    },
  });
  await requestServiceCdpDetach({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpDetachRecorder.fetch,
    serviceTabHandle: tabHandle,
  });
  assert.equal(cdpDetachRecorder.calls[0].body.action, 'cdp_detach');
  assert.equal(cdpDetachRecorder.calls[0].body.browserId, 'session:acs');
  assert.deepEqual(
    createServiceEvaluateRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      script: 'document.title',
      timeoutMs: 1000,
      maxReturnBytes: 128,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'evaluate',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      script: 'document.title',
      returnByValue: true,
      timeoutMs: 1000,
      maxReturnBytes: 128,
      serviceTabHandle: tabHandle,
    },
  );
  // A borrowed handle identifies the target, never the requesting client.
  const borrowedHandleRequest = {
    serviceName: 'AnotherService',
    agentName: 'another-agent',
    taskName: 'cross-client-evaluation',
    serviceTabHandle: {
      ...tabHandle,
      profileAccess: {
        subjectId: 'client:owner',
        identityAssurance: 'registered-capability',
      },
    },
    script: 'document.title',
    timeoutMs: 1000,
    maxReturnBytes: 128,
  };
  const borrowedHandleEvaluate = createServiceEvaluateRequest(borrowedHandleRequest);
  assert.equal(borrowedHandleEvaluate.clientSubjectId, undefined);
  assert.equal(borrowedHandleEvaluate.identityAssurance, undefined);
  const explicitCallerEvaluate = createServiceEvaluateRequest({
    ...borrowedHandleRequest,
    clientSubjectId: 'client:caller',
    identityAssurance: 'self-declared',
  });
  assert.equal(explicitCallerEvaluate.clientSubjectId, 'client:caller');
  assert.equal(explicitCallerEvaluate.identityAssurance, 'self-declared');
  const overriddenEvaluateRequest = createServiceEvaluateRequest({
    serviceTabHandle: tabHandle,
    browserId: 'session:override',
    sessionName: 'override-session',
    targetId: 'override-target',
    runtimeProfile: 'runtime-override',
    profileId: 'profile-override',
    script: 'document.title',
    timeoutMs: 1000,
    maxReturnBytes: 128,
  });
  assert.deepEqual(
    {
      browserId: overriddenEvaluateRequest.browserId,
      sessionName: overriddenEvaluateRequest.sessionName,
      targetId: overriddenEvaluateRequest.targetId,
      runtimeProfile: overriddenEvaluateRequest.runtimeProfile,
      profileId: overriddenEvaluateRequest.profileId,
    },
    {
      browserId: 'session:override',
      sessionName: 'override-session',
      targetId: 'override-target',
      runtimeProfile: 'runtime-override',
      profileId: 'profile-override',
    },
  );
  assert.throws(
    () =>
      createServiceEvaluateRequest({
        serviceTabHandle: tabHandle,
        timeoutMs: 1000,
        maxReturnBytes: 128,
      }),
    /requires script or expression/,
  );
  assert.throws(
    () =>
      createServiceEvaluateRequest({
        serviceTabHandle: tabHandle,
        script: 'document.title',
        timeoutMs: 0,
        maxReturnBytes: 128,
      }),
    /positive timeoutMs/,
  );
  assert.throws(
    () =>
      createServiceEvaluateRequest({
        serviceTabHandle: {
          ...tabHandle,
          valid: false,
          staleReason: 'tab_closed',
        },
        script: 'document.title',
        timeoutMs: 1000,
        maxReturnBytes: 128,
      }),
    /service tab handle is stale: tab_closed/,
  );
  const evaluateRecorder = createFetchRecorder({
    success: true,
    data: {
      ok: true,
      action: 'evaluate',
      result: 'Example',
      resultTruncated: false,
      resultBytes: 9,
      maxReturnBytes: 128,
    },
  });
  await requestServiceEvaluate({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: evaluateRecorder.fetch,
    serviceTabHandle: tabHandle,
    expression: 'document.title',
    timeoutMs: 1000,
    maxReturnBytes: 128,
  });
  assert.equal(evaluateRecorder.calls[0].body.action, 'evaluate');
  assert.equal(evaluateRecorder.calls[0].body.script, 'document.title');
  assert.equal(evaluateRecorder.calls[0].body.returnByValue, true);
  assert.deepEqual(evaluateRecorder.calls[0].body.serviceTabHandle, tabHandle);
  const evaluateAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await evaluateServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: evaluateAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    script: 'document.title',
    timeoutMs: 1000,
    maxReturnBytes: 128,
  });
  assert.equal(evaluateAliasRecorder.calls[0].body.action, 'evaluate');
  assert.deepEqual(
    createServiceDiagnosticsRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      includeScreenshot: true,
      screenshotDir: '/tmp/agent-browser-diagnostics',
      maxConsoleEntries: 5,
      maxErrorEntries: 3,
      maxRequestEntries: 4,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'diagnostics',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      serviceTabHandle: tabHandle,
      includeScreenshot: true,
      screenshotDir: '/tmp/agent-browser-diagnostics',
      maxConsoleEntries: 5,
      maxErrorEntries: 3,
      maxRequestEntries: 4,
    },
  );
  assert.throws(
    () =>
      createServiceDiagnosticsRequest({
        serviceTabHandle: {
          ...tabHandle,
          valid: false,
          staleReason: 'tab_closed',
        },
      }),
    /service tab handle is stale: tab_closed/,
  );
  const diagnosticsRecorder = createFetchRecorder({
    success: true,
    data: {
      ok: true,
      action: 'diagnostics',
      compact: true,
      browserId: 'session:acs',
      tabId: 'target:target-1',
      serviceTabHandle: tabHandle,
      controlPlaneAttestation: {
        schemaVersion: 'agent-browser.service-control-plane-attestation.v1',
        observedAt: '2026-08-21T22:00:00Z',
        complete: false,
        browserOwner: null,
        processIdentity: null,
        profileLease: null,
        handoffReceipt: null,
        missingProofs: ['browser_owner'],
      },
      console: { count: 0, returned: 0, messages: [] },
      errors: { count: 0, returned: 0, errors: [] },
      requests: { count: 0, returned: 0, items: [] },
    },
  });
  const diagnosticsResponse = await requestServiceDiagnostics({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: diagnosticsRecorder.fetch,
    serviceTabHandle: tabHandle,
    maxConsoleEntries: 5,
  });
  assert.equal(diagnosticsRecorder.calls[0].body.action, 'diagnostics');
  assert.equal(diagnosticsRecorder.calls[0].body.maxConsoleEntries, 5);
  assert.deepEqual(diagnosticsRecorder.calls[0].body.serviceTabHandle, tabHandle);
  assert.deepEqual(diagnosticsResponse.data.controlPlaneAttestation.missingProofs, [
    'browser_owner',
  ]);
  assert.deepEqual(classifyServiceControlPlaneAuthority(diagnosticsResponse), {
    mode: 'observation_only',
    observationCapable: true,
    effectCapable: false,
    missingProofs: ['browser_owner'],
    reason: 'missing_control_plane_proof:browser_owner',
    serviceTabHandle: tabHandle,
  });
  assert.deepEqual(
    classifyServiceControlPlaneAuthority({
      success: true,
      data: {
        serviceTabHandle: tabHandle,
        controlPlaneAttestation: {
          complete: true,
          missingProofs: [],
        },
      },
    }),
    {
      mode: 'effect_capable',
      observationCapable: true,
      effectCapable: true,
      missingProofs: [],
      reason: null,
      serviceTabHandle: tabHandle,
    },
  );
  const unavailableAuthority = classifyServiceControlPlaneAuthority({ success: true, data: {} });
  assert.equal(unavailableAuthority.mode, 'unavailable');
  assert.equal(unavailableAuthority.reason, 'service_tab_handle_unavailable');
  assert.equal(unavailableAuthority.effectCapable, false);
  assert.equal(unavailableAuthority.clientRecovery.coverage, 'registered');
  assert.equal(unavailableAuthority.clientRecovery.recipe, 'serviceTabHandleReadback');
  assert.equal(unavailableAuthority.clientRecovery.automaticExecutionAllowed, false);
  assert.equal(unavailableAuthority.occurrenceId, null);
  assert.equal(unavailableAuthority.clientRecovery.logging.state, 'not_attempted');
  const staleOwnerFailure = {code: 'owner_scope_refused', occurrenceId: 'original-occurrence', logging: {state: 'recorded'}};
  const staleOwnerPlan = {originalRequestId: 'original-request'};
  const staleAuthority = classifyServiceControlPlaneAuthority({success: true, data: {
    serviceTabHandle: {...tabHandle, valid: false, staleReason: 'tab_closed'},
    failure: staleOwnerFailure, recoveryPlan: staleOwnerPlan, uncertainty: 'retained',
  }});
  assert.equal(staleAuthority.reason, 'service_tab_handle_unavailable:tab_closed');
  assert.equal(staleAuthority.failure, staleOwnerFailure);
  assert.equal(staleAuthority.occurrenceId, staleOwnerFailure.occurrenceId);
  assert.equal(staleAuthority.logging, staleOwnerFailure.logging);
  assert.equal(staleAuthority.recoveryPlan, staleOwnerPlan);
  assert.equal(staleAuthority.uncertainty, 'retained');
  assert.equal(staleAuthority.clientRecovery.code, 'service_tab_handle_unavailable');
  const diagnosticsAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await getServiceTabDiagnostics({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: diagnosticsAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
  });
  assert.equal(diagnosticsAliasRecorder.calls[0].body.action, 'diagnostics');
  const probeRecipe = {
    detectors: [
      { id: 'title', type: 'url_title' },
      { id: 'identity', type: 'selector_text', selector: '[data-account]' },
    ],
    expectedIdentity: 'acct@example.test',
    recordFreshness: {
      targetServiceId: 'acs',
      accountId: 'acct@example.test',
      profileId: 'journal-acs',
    },
  };
  assert.deepEqual(
    createServiceProbeRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      probe: probeRecipe,
      timeoutMs: 1000,
      maxReturnBytes: 256,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'probe',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      timeoutMs: 1000,
      maxReturnBytes: 256,
      serviceTabHandle: tabHandle,
      probe: probeRecipe,
    },
  );
  assert.throws(
    () =>
      createServiceProbeRequest({
        serviceTabHandle: tabHandle,
        probe: {},
        timeoutMs: 1000,
        maxReturnBytes: 128,
      }),
    /probe.detectors array/,
  );
  assert.throws(
    () =>
      createServiceProbeRequest({
        serviceTabHandle: {
          ...tabHandle,
          valid: false,
          staleReason: 'tab_closed',
        },
        probe: { detectors: [{ id: 'title', type: 'url_title' }] },
        timeoutMs: 1000,
        maxReturnBytes: 128,
      }),
    /service tab handle is stale: tab_closed/,
  );
  const probeRecorder = createFetchRecorder({
    success: true,
    data: {
      ok: true,
      action: 'probe',
      observedAt: '2026-06-14T00:00:00Z',
      identity: { confidence: 'high', detectedIdentity: 'acct@example.test' },
      detectors: [{ id: 'title', type: 'url_title', ok: true }],
      serviceTabHandle: tabHandle,
    },
  });
  await requestServiceProbe({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: probeRecorder.fetch,
    serviceTabHandle: tabHandle,
    probe: probeRecipe,
    timeoutMs: 1000,
    maxReturnBytes: 256,
  });
  assert.equal(probeRecorder.calls[0].body.action, 'probe');
  assert.deepEqual(probeRecorder.calls[0].body.probe, probeRecipe);
  assert.equal(probeRecorder.calls[0].body.timeoutMs, 1000);
  assert.equal(probeRecorder.calls[0].body.maxReturnBytes, 256);
  const probeAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await probeServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: probeAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    probe: { detectors: [{ id: 'title', type: 'url_title' }] },
    timeoutMs: 1000,
    maxReturnBytes: 128,
  });
  assert.equal(probeAliasRecorder.calls[0].body.action, 'probe');
  const uiAction = {
    recipeId: 'generic-ui',
    steps: [
      { id: 'find-main', type: 'find', selector: 'main' },
      { id: 'fill-query', type: 'fill', selector: '#query', value: 'search text' },
    ],
  };
  assert.deepEqual(
    createServiceUiActionRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      uiAction,
      timeoutMs: 1000,
      maxTextBytes: 256,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'ui_action',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      timeoutMs: 1000,
      maxTextBytes: 256,
      serviceTabHandle: tabHandle,
      uiAction,
    },
  );
  assert.throws(
    () =>
      createServiceUiActionRequest({
        serviceTabHandle: tabHandle,
        uiAction: { steps: [] },
        timeoutMs: 1000,
      }),
    /uiAction\.steps/,
  );
  assert.throws(
    () =>
      createServiceUiActionRequest({
        serviceTabHandle: { ...tabHandle, valid: false, staleReason: 'tab_closed' },
        uiAction,
        timeoutMs: 1000,
      }),
    /service tab handle is stale: tab_closed/,
  );
  const uiActionRecorder = createFetchRecorder({
    success: true,
    data: { ok: true, action: 'ui_action', steps: [{ id: 'find-main', ok: true }] },
  });
  await requestServiceUiAction({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: uiActionRecorder.fetch,
    serviceTabHandle: tabHandle,
    uiAction,
    timeoutMs: 1000,
  });
  assert.equal(uiActionRecorder.calls[0].body.action, 'ui_action');
  assert.deepEqual(uiActionRecorder.calls[0].body.uiAction, uiAction);
  const uiActionAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await runServiceUiAction({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: uiActionAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    uiAction,
    timeoutMs: 1000,
  });
  assert.equal(uiActionAliasRecorder.calls[0].body.action, 'ui_action');
  const networkCapture = {
    recipeId: 'generic-network',
    urlPatterns: ['/api/data'],
    methods: ['GET'],
    resourceTypes: ['Fetch', 'XHR'],
    status: '2xx',
    maxEvents: 2,
  };
  assert.deepEqual(
    createServiceNetworkCaptureRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      networkCapture,
      timeoutMs: 2000,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'network_capture',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      timeoutMs: 2000,
      serviceTabHandle: tabHandle,
      networkCapture,
    },
  );
  assert.throws(
    () =>
      createServiceNetworkCaptureRequest({
        serviceTabHandle: tabHandle,
        networkCapture: { maxEvents: 0 },
        timeoutMs: 1000,
      }),
    /networkCapture\.maxEvents/,
  );
  assert.throws(
    () =>
      createServiceNetworkCaptureRequest({
        serviceTabHandle: tabHandle,
        networkCapture: { maxEvents: 1, captureBodies: true },
        timeoutMs: 1000,
      }),
    /maxBodyBytes/,
  );
  assert.throws(
    () =>
      createServiceNetworkCaptureRequest({
        serviceTabHandle: { ...tabHandle, valid: false, staleReason: 'tab_closed' },
        networkCapture,
        timeoutMs: 1000,
      }),
    /service tab handle is stale: tab_closed/,
  );
  const networkCaptureRecorder = createFetchRecorder({
    success: true,
    data: { ok: true, action: 'network_capture', events: [] },
  });
  await requestServiceNetworkCapture({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: networkCaptureRecorder.fetch,
    serviceTabHandle: tabHandle,
    networkCapture: { ...networkCapture, captureBodies: true, maxBodyBytes: 128 },
    timeoutMs: 1000,
  });
  assert.equal(networkCaptureRecorder.calls[0].body.action, 'network_capture');
  assert.equal(networkCaptureRecorder.calls[0].body.maxBodyBytes, 128);
  const networkCaptureAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await captureServiceNetwork({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: networkCaptureAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    networkCapture,
    timeoutMs: 1000,
  });
  assert.equal(networkCaptureAliasRecorder.calls[0].body.action, 'network_capture');
  const fileTransfer = {
    recipeId: 'generic-file-transfer',
    upload: {
      labelText: 'Upload report',
      files: ['/tmp/report.txt'],
      allowedPaths: ['/tmp'],
      maxFiles: 1,
    },
    download: {
      selector: '#download',
      directory: '/tmp/downloads',
      allowedDirectories: ['/tmp'],
      expectedFileName: 'report.txt',
      maxBytes: 1024,
    },
  };
  assert.deepEqual(
    createServiceFileTransferRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      fileTransfer,
      timeoutMs: 2000,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'file_transfer',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      timeoutMs: 2000,
      serviceTabHandle: tabHandle,
      fileTransfer,
    },
  );
  assert.throws(
    () =>
      createServiceFileTransferRequest({
        serviceTabHandle: tabHandle,
        fileTransfer: { upload: { selector: '#file', files: ['/tmp/a.txt'], maxFiles: 1 } },
        timeoutMs: 1000,
      }),
    /allowedPaths/,
  );
  assert.throws(
    () =>
      createServiceFileTransferRequest({
        serviceTabHandle: tabHandle,
        fileTransfer: {
          upload: {
            selector: '#file',
            files: ['/tmp/a.txt', '/tmp/b.txt'],
            allowedPaths: ['/tmp'],
            maxFiles: 1,
          },
        },
        timeoutMs: 1000,
      }),
    /maxFiles/,
  );
  assert.throws(
    () =>
      createServiceFileTransferRequest({
        serviceTabHandle: tabHandle,
        fileTransfer: { download: { selector: '#download', directory: '/tmp/downloads' } },
        timeoutMs: 1000,
      }),
    /allowedDirectories/,
  );
  assert.throws(
    () =>
      createServiceFileTransferRequest({
        serviceTabHandle: { ...tabHandle, valid: false, staleReason: 'tab_closed' },
        fileTransfer,
        timeoutMs: 1000,
      }),
    /service tab handle is stale: tab_closed/,
  );
  const fileTransferRecorder = createFetchRecorder({
    success: true,
    data: { ok: true, action: 'file_transfer', upload: { uploaded: 1 } },
  });
  await requestServiceFileTransfer({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: fileTransferRecorder.fetch,
    serviceTabHandle: tabHandle,
    fileTransfer,
    timeoutMs: 1000,
  });
  assert.equal(fileTransferRecorder.calls[0].body.action, 'file_transfer');
  assert.deepEqual(fileTransferRecorder.calls[0].body.fileTransfer, fileTransfer);
  const fileTransferAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await transferServiceFiles({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: fileTransferAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    fileTransfer,
    timeoutMs: 1000,
  });
  assert.equal(fileTransferAliasRecorder.calls[0].body.action, 'file_transfer');
  assert.deepEqual(
    createServiceTabHandleRefreshRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      serviceTabHandle: tabHandle,
      repairPolicy: 'open_if_missing',
      url: 'https://example.com/recover',
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'probeACSwebsite',
      action: 'tab_handle_refresh',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      repairPolicy: 'open_if_missing',
      url: 'https://example.com/recover',
      serviceTabHandle: tabHandle,
    },
  );
  const staleTabHandle = { ...tabHandle, valid: false, staleReason: 'tab_closed' };
  assert.deepEqual(
    createServiceTabHandleRefreshRequest({
      serviceTabHandle: staleTabHandle,
      repairPolicy: 'replace_duplicates',
      desiredUrl: 'https://example.com/recover',
    }),
    {
      action: 'tab_handle_refresh',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      repairPolicy: 'replace_duplicates',
      desiredUrl: 'https://example.com/recover',
      serviceTabHandle: staleTabHandle,
    },
  );
  assert.throws(
    () =>
      createServiceTabHandleRefreshRequest({
        serviceTabHandle: tabHandle,
        repairPolicy: 'surprise_me',
      }),
    /repairPolicy/,
  );
  const refreshRecorder = createFetchRecorder({
    success: true,
    data: {
      ok: true,
      action: 'tab_handle_refresh',
      refreshed: true,
      decision: 'exact_handle_still_valid',
      serviceTabHandle: tabHandle,
      duplicateCleanupAttempted: false,
      peerCleanupAttempted: false,
      duplicateTargetCleanup: {
        policy: 'preserve',
        attempted: false,
        closedCount: 0,
        closedTargets: [],
        failedTargets: [],
      },
    },
  });
  const refreshResponse = await requestServiceTabHandleRefresh({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: refreshRecorder.fetch,
    serviceTabHandle: tabHandle,
    repairPolicy: 'reject_only',
  });
  assert.equal(refreshRecorder.calls[0].body.action, 'tab_handle_refresh');
  assert.equal(refreshRecorder.calls[0].body.repairPolicy, 'reject_only');
  assert.equal(refreshResponse.data.duplicateCleanupAttempted, false);
  assert.equal(refreshResponse.data.peerCleanupAttempted, false);
  assert.equal(refreshResponse.data.duplicateTargetCleanup.attempted, false);
  const refreshAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await refreshServiceTabHandle({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: refreshAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
    repairPolicy: 'reuse_compatible',
  });
  assert.equal(refreshAliasRecorder.calls[0].body.action, 'tab_handle_refresh');
  assert.deepEqual(
    createServiceTabHandleReleaseRequest({
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'releaseACSwebsite',
      serviceTabHandle: tabHandle,
    }),
    {
      serviceName: 'JournalDownloader',
      agentName: 'article-probe-agent',
      taskName: 'releaseACSwebsite',
      action: 'tab_handle_release',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      serviceTabHandle: tabHandle,
    },
  );
  assert.deepEqual(
    createServiceTabHandleReleaseRequest({
      serviceTabHandle: staleTabHandle,
    }),
    {
      action: 'tab_handle_release',
      browserId: 'session:acs',
      runtimeProfile: 'acs-work',
      profileId: 'acs-work',
      sessionName: 'acs',
      targetId: 'target-1',
      serviceTabHandle: staleTabHandle,
    },
  );
  const releaseRecorder = createFetchRecorder({
    success: true,
    data: {
      ok: true,
      action: 'tab_handle_release',
      released: true,
      browserProcessPreserved: true,
      sessionRoutePreserved: true,
    },
  });
  await requestServiceTabHandleRelease({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: releaseRecorder.fetch,
    serviceTabHandle: tabHandle,
  });
  assert.equal(releaseRecorder.calls[0].body.action, 'tab_handle_release');
  const releaseAliasRecorder = createFetchRecorder({ success: true, data: { ok: true } });
  await releaseServiceTabHandle({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: releaseAliasRecorder.fetch,
    serviceTabHandle: tabHandle,
  });
  assert.equal(releaseAliasRecorder.calls[0].body.action, 'tab_handle_release');
  assert.deepEqual(tabRecorder.calls[0].body, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    siteId: 'acs',
    loginId: 'acs',
    targetServiceId: 'acs',
    action: 'tab_new',
    params: {
      url: 'https://example.com/new',
    },
  });
  const tabAliasRecorder = createFetchRecorder({
    success: true,
    data: {
      serviceTabHandle: tabHandle,
    },
  });
  await requestServiceTabFromAccessPlan({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: tabAliasRecorder.fetch,
    accessPlan,
    url: 'https://example.com/alias',
  });
  assert.equal(tabAliasRecorder.calls[0].body.action, 'tab_new');
  assert.equal(tabAliasRecorder.calls[0].body.params.url, 'https://example.com/alias');
  const sharedProfileTabResponse = {
    success: true,
    data: {
      runtimeProfile: 'last30days-facebook',
      profileId: 'last30days-facebook',
      browserId: 'browser-shared',
      sessionId: 'shared-session',
      targetId: 'target-shared',
      sharedAcquisition: {
        mode: 'tab_new',
        browserId: 'browser-shared',
        sessionName: 'shared-session',
        browserReused: true,
        tabOpened: true,
        duplicateProcessPolicy: 'reject_duplicate_process',
      },
      serviceTabHandle: {
        ...tabHandle,
        browserId: 'browser-shared',
        sessionName: 'shared-session',
        tabId: 'target-shared',
        targetId: 'target-shared',
        profileId: 'last30days-facebook',
      },
    },
  };
  assert.deepEqual(summarizeServiceSharedProfileAcquisition(sharedProfileTabResponse), {
    available: true,
    recommendedAction: 'reuse_existing_browser',
    acquisitionMode: 'tab_new',
    requestedProfile: 'last30days-facebook',
    plannedProfile: 'last30days-facebook',
    runtimeProfile: 'last30days-facebook',
    profileId: 'last30days-facebook',
    browserId: 'browser-shared',
    sessionName: 'shared-session',
    tabId: 'target-shared',
    targetId: 'target-shared',
    browserReused: true,
    tabOpened: true,
    profileProcessPolicy: null,
    clientSharingPolicy: null,
    duplicateProcessPolicy: 'reject_duplicate_process',
    requiresRouteHints: true,
    routeHintFields: [],
    serviceTabHandle: sharedProfileTabResponse.data.serviceTabHandle,
    summary:
      'shared_profile_acquisition available=true mode=tab_new requestedProfile=last30days-facebook plannedProfile=last30days-facebook browser=browser-shared session=shared-session tab=target-shared duplicateProcessPolicy=reject_duplicate_process routeHints=true',
  });
  const routeBoundRemoteViewResponse = {
    success: true,
    data: {
      status: 'opened',
      intent: {
        runtime_profile: 'last30days-facebook',
        browser_host: 'remote_headed',
      },
      browserId: 'session:social',
      sessionName: 'social',
      routeId: 'route-social',
      displayAllocationId: 'display-social',
      sharedAcquisition: {
        policy: 'shared_browser_tabs',
        mode: 'remote_view_open',
        action: 'opened_route_bound_handoff',
        recommendedAction: 'open_shared_profile_tab',
        browserReused: true,
        tabOpened: true,
        duplicateProcessPolicy: 'reject_duplicate_process',
        browserId: 'session:social',
        sessionName: 'social',
        profileId: 'last30days-facebook',
        requestedProfile: 'last30days-facebook',
        plannedProfile: 'last30days-facebook',
        requiresRouteHints: true,
        routeHintFields: ['browserId', 'sessionName', 'routeId', 'displayAllocationId'],
      },
      tab: {
        targetId: 'target-x',
        profileId: 'last30days-facebook',
        serviceTabHandle: {
          ...tabHandle,
          browserId: 'session:social',
          sessionName: 'social',
          tabId: 'target:target-x',
          targetId: 'target-x',
          profileId: 'last30days-facebook',
        },
      },
    },
  };
  assert.deepEqual(summarizeServiceSharedProfileAcquisition(routeBoundRemoteViewResponse), {
    available: true,
    recommendedAction: 'open_shared_profile_tab',
    acquisitionMode: 'remote_view_open',
    requestedProfile: 'last30days-facebook',
    plannedProfile: 'last30days-facebook',
    runtimeProfile: 'last30days-facebook',
    profileId: 'last30days-facebook',
    browserId: 'session:social',
    sessionName: 'social',
    tabId: 'target-x',
    targetId: 'target-x',
    browserReused: true,
    tabOpened: true,
    profileProcessPolicy: null,
    clientSharingPolicy: 'shared_browser_tabs',
    duplicateProcessPolicy: 'reject_duplicate_process',
    requiresRouteHints: true,
    routeHintFields: ['browserId', 'sessionName', 'routeId', 'displayAllocationId'],
    serviceTabHandle: routeBoundRemoteViewResponse.data.tab.serviceTabHandle,
    summary:
      'shared_profile_acquisition available=true mode=remote_view_open requestedProfile=last30days-facebook plannedProfile=last30days-facebook browser=session:social session=social tab=target-x duplicateProcessPolicy=reject_duplicate_process routeHints=true',
  });
  const cdpFreeLaunchRecorder = createFetchRecorder({
    success: true,
    data: {
      launched: true,
      cdpFree: true,
      cdpAttachmentAllowed: false,
      browserId: 'session:canva',
      browserPid: 4242,
      userDataDir: '/tmp/canva',
      supportedOperations: ['process_lifecycle', 'profile_lease', 'service_state'],
      unsupportedOperations: ['cdp_commands', 'snapshot', 'screenshot', 'dom_interaction'],
      unsupportedCommands: SERVICE_REQUEST_ACTIONS.filter((action) => action !== 'cdp_free_launch'),
    },
  });
  const cdpFreeLaunchResponse = await requestServiceCdpFreeLaunch({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpFreeLaunchRecorder.fetch,
    accessPlan: cdpFreeAccessPlan,
    url: 'https://www.canva.com/',
  });
  assert.equal(cdpFreeLaunchResponse.data.cdpFree, true);
  assert.ok(cdpFreeLaunchResponse.data.unsupportedCommands.includes('snapshot'));
  assert.ok(cdpFreeLaunchResponse.data.unsupportedCommands.includes('click'));
  const cdpFreeAvailability = summarizeServiceCdpFreeLaunchAvailability(cdpFreeLaunchResponse.data);
  assert.deepEqual(cdpFreeAvailability.availableCommands, ['cdp_free_launch']);
  assert.equal(cdpFreeAvailability.unsupportedCommands.includes('snapshot'), true);
  assert.equal(cdpFreeAvailability.unsupportedCommands.includes('click'), true);
  assert.equal(cdpFreeAvailability.controlPlaneMode, 'cdp_free');
  assert.equal(cdpFreeAvailability.lifecycleOnly, true);
  assert.equal(cdpFreeAvailability.hasUnsupportedCommandList, true);
  assert.equal(isServiceCdpFreeActionAvailable(cdpFreeLaunchResponse.data, 'cdp_free_launch'), true);
  assert.equal(isServiceCdpFreeActionAvailable(cdpFreeLaunchResponse.data, 'snapshot'), false);
  assert.deepEqual(cdpFreeLaunchRecorder.calls[0].body, {
    serviceName: 'CanvaCLI',
    agentName: 'article-probe-agent',
    taskName: 'openCanva',
    targetServiceIds: ['canva'],
    profileLeasePolicy: 'wait',
    requiresCdpFree: true,
    cdpAttachmentAllowed: false,
    action: 'cdp_free_launch',
    url: 'https://www.canva.com/',
    params: {
      url: 'https://www.canva.com/',
    },
  });
  const plannedTabRecorder = createFetchRecorder({ success: true, data: { jobId: 'job-planned-tab' } });
  const plannedTabResponse = await requestServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: plannedTabRecorder.fetch,
    accessPlan,
    url: 'https://example.com/from-plan',
    jobTimeoutMs: 60_000,
  });
  assert.deepEqual(plannedTabResponse, { success: true, data: { jobId: 'job-planned-tab' } });
  assert.deepEqual(plannedTabRecorder.calls[0].body, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'plannedProbeACSwebsite',
    targetServiceIds: ['acs'],
    profileLeasePolicy: 'wait',
    action: 'tab_new',
    params: {
      browserHost: 'remote_headed',
      displayIsolation: 'private_virtual_display',
      url: 'https://example.com/from-plan',
    },
    jobTimeoutMs: 60_000,
  });
  const blockedTabRecorder = createFetchRecorder({ success: true, data: { jobId: 'should-not-run' } });
  await assert.rejects(
    () =>
      requestServiceTab({
        baseUrl: 'http://127.0.0.1:4849',
        fetch: blockedTabRecorder.fetch,
        accessPlan: manualSeedingAccessPlan,
        url: 'https://accounts.google.com',
      }),
    /requires manual profile seeding/,
  );
  assert.equal(blockedTabRecorder.calls.length, 0);

  const overrideTabRecorder = createFetchRecorder({ success: true, data: { jobId: 'job-manual-override' } });
  const overrideTabResponse = await requestServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: overrideTabRecorder.fetch,
    accessPlan: manualSeedingAccessPlan,
    allowManualAction: true,
    url: 'https://accounts.google.com',
  });
  assert.deepEqual(overrideTabResponse, { success: true, data: { jobId: 'job-manual-override' } });
  assert.deepEqual(overrideTabRecorder.calls[0].body, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'seedThenProbeGoogle',
    targetServiceIds: ['google'],
    profileLeasePolicy: 'wait',
    action: 'tab_new',
    blockedByManualAction: true,
    manualSeedingRequired: true,
    allowManualAction: true,
    params: {
      url: 'https://accounts.google.com',
    },
  });

  const accessPlanWorkflow = createAccessPlanToServiceRequestFetchRecorder();
  const observedAccessPlan = await getServiceAccessPlan({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: accessPlanWorkflow.fetch,
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    loginId: 'acs',
    targetServiceId: 'acs',
  });
  const accessPlanTabResponse = await requestServiceTab({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: accessPlanWorkflow.fetch,
    accessPlan: observedAccessPlan,
    url: 'https://example.com/access-plan-workflow',
    jobTimeoutMs: 90_000,
  });
  assert.deepEqual(accessPlanTabResponse, {
    success: true,
    data: { jobId: 'job-access-plan-tab' },
  });
  assert.equal(accessPlanWorkflow.calls.length, 2);
  assert.equal(
    accessPlanWorkflow.calls[0].url,
    'http://127.0.0.1:4849/api/service/access-plan?serviceName=JournalDownloader&agentName=article-probe-agent&taskName=probeACSwebsite&loginId=acs&targetServiceId=acs',
  );
  assert.deepEqual(accessPlanWorkflow.calls[1].body, {
    serviceName: 'JournalDownloader',
    agentName: 'article-probe-agent',
    taskName: 'probeACSwebsite',
    loginId: 'acs',
    targetServiceId: 'acs',
    profileLeasePolicy: 'wait',
    action: 'tab_new',
    params: {
      url: 'https://example.com/access-plan-workflow',
    },
    jobTimeoutMs: 90_000,
  });

  const cdpFreeAccessPlanWorkflow = createCdpFreeAccessPlanToServiceRequestFetchRecorder();
  const observedCdpFreeAccessPlan = await getServiceAccessPlan({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpFreeAccessPlanWorkflow.fetch,
    serviceName: 'CanvaCLI',
    agentName: 'canva-cli-agent',
    taskName: 'openCanvaWorkspace',
    loginId: 'canva',
    targetServiceId: 'canva',
  });
  assert.equal(
    observedCdpFreeAccessPlan.decision.serviceRequest.cdpFreeAvailability.availableCommands.includes(
      'cdp_free_launch',
    ),
    true,
  );
  const accessPlanCdpFreeResponse = await requestServiceCdpFreeLaunch({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: cdpFreeAccessPlanWorkflow.fetch,
    accessPlan: observedCdpFreeAccessPlan,
    url: 'https://www.canva.com/',
    jobTimeoutMs: 120_000,
  });
  assert.deepEqual(accessPlanCdpFreeResponse, {
    success: true,
    data: { jobId: 'job-access-plan-cdp-free' },
  });
  assert.equal(cdpFreeAccessPlanWorkflow.calls.length, 2);
  assert.equal(
    cdpFreeAccessPlanWorkflow.calls[0].url,
    'http://127.0.0.1:4849/api/service/access-plan?serviceName=CanvaCLI&agentName=canva-cli-agent&taskName=openCanvaWorkspace&loginId=canva&targetServiceId=canva',
  );
  assert.deepEqual(cdpFreeAccessPlanWorkflow.calls[1].body, {
    serviceName: 'CanvaCLI',
    agentName: 'canva-cli-agent',
    taskName: 'openCanvaWorkspace',
    loginId: 'canva',
    targetServiceId: 'canva',
    profileLeasePolicy: 'wait',
    requiresCdpFree: true,
    cdpAttachmentAllowed: false,
    action: 'cdp_free_launch',
    url: 'https://www.canva.com/',
    params: {
      url: 'https://www.canva.com/',
    },
    jobTimeoutMs: 120_000,
  });

  const takeoverRequest = createServiceRequest({
    serviceName: 'agent-browser-dashboard',
    agentName: 'operator',
    taskName: 'workspace-viewport-takeover',
    action: 'view_takeover',
    params: {
      browserId: 'session:rdp-hardening-a',
      sessionName: 'rdp-hardening-a',
      streamId: 'remote-headed-view',
      provider: 'rdp_gateway',
      openMode: 'iframe',
    },
    jobTimeoutMs: 5000,
  });
  assert.equal(takeoverRequest.action, 'view_takeover');
  assert.equal(takeoverRequest.params.browserId, 'session:rdp-hardening-a');
  assert.deepEqual(createServiceRequestMcpToolCall(takeoverRequest), {
    name: 'service_request',
    arguments: takeoverRequest,
  });

  const routeCheckoutRequest = createServiceRemoteViewRouteCheckoutRequest({
    serviceName: 'agent-browser-dashboard',
    agentName: 'operator',
    taskName: 'route-checkout',
    displayAllocationId: 'display-a',
    routePoolEntryId: 'pool-a',
    routeId: 'route-a',
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    streamId: 'remote-headed-view',
    provider: 'rdp_gateway',
    frameUrl: 'https://guac.example/#/client/route-a',
  });
  assert.equal(routeCheckoutRequest.action, 'service_remote_view_route_checkout');
  assert.equal(routeCheckoutRequest.serviceName, 'agent-browser-dashboard');
  assert.deepEqual(routeCheckoutRequest.params, {
    displayAllocationId: 'display-a',
    routeId: 'route-a',
    routePoolEntryId: 'pool-a',
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    streamId: 'remote-headed-view',
    provider: 'rdp_gateway',
    frameUrl: 'https://guac.example/#/client/route-a',
  });

  const routeOpenRequest = createServiceRemoteViewOpenRequest({
    serviceName: 'agent-browser-dashboard',
    agentName: 'operator',
    taskName: 'route-open',
    displayAllocationId: 'display-a',
    routePoolEntryId: 'pool-a',
    routePoolEntry: {
      id: 'pool-a',
      routeId: 'route-a',
      frameUrl: 'https://guac.example/#/client/route-a',
    },
    routePool: [
      {
        id: 'pool-a',
        routeId: 'route-a',
      },
    ],
    routeId: 'route-a',
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    streamId: 'remote-headed-view',
    viewStreamProvider: 'rdp_gateway',
    frameUrl: 'https://guac.example/#/client/route-a',
    url: 'https://www.linkedin.com/',
  });
  assert.equal(routeOpenRequest.action, 'remote_view_open');
  assert.equal(routeOpenRequest.serviceName, 'agent-browser-dashboard');
  // Routing must agree with the action metadata used to persist the handoff.
  assert.equal(routeOpenRequest.browserId, 'session:rdp-a');
  assert.equal(routeOpenRequest.sessionName, 'rdp-a');
  const plannedSessionOpen = createServiceRemoteViewOpenRequest({
    sessionName: 'planned-profile-session',
    runtimeProfile: 'planned-profile',
    params: { sessionName: 'stale-action-session' },
  });
  assert.equal(plannedSessionOpen.sessionName, 'planned-profile-session');
  assert.equal(plannedSessionOpen.params.sessionName, 'planned-profile-session');
  assert.equal(Object.hasOwn(plannedSessionOpen, 'browserId'), false);
  assert.deepEqual(routeOpenRequest.params, {
    displayAllocationId: 'display-a',
    routeId: 'route-a',
    routePoolEntryId: 'pool-a',
    routePoolEntry: {
      id: 'pool-a',
      routeId: 'route-a',
      frameUrl: 'https://guac.example/#/client/route-a',
    },
    routePool: [
      {
        id: 'pool-a',
        routeId: 'route-a',
      },
    ],
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    streamId: 'remote-headed-view',
    viewStreamProvider: 'rdp_gateway',
    frameUrl: 'https://guac.example/#/client/route-a',
    url: 'https://www.linkedin.com/',
  });

  const routeReleaseRequest = createServiceRemoteViewRouteReleaseRequest({
    serviceName: 'agent-browser-dashboard',
    routeId: 'route-a',
  });
  assert.equal(routeReleaseRequest.action, 'service_remote_view_route_release');
  assert.deepEqual(routeReleaseRequest.params, { routeId: 'route-a' });

  const routePoolRepairRequest = createServiceRoutePoolRepairRequest({
    serviceName: 'agent-browser-dashboard',
    apply: false,
    staleCheckouts: true,
    stalePendingAcquisitions: true,
    acquisitionLeaseId: 'lease-terminal',
    serviceState: {
      routePool: {},
    },
  });

  assert.equal(
    createServiceManualSeedingAcquireRequest({
      profileId: 'contractor-portal',
      targetServiceId: 'odollo-contractor-portal',
    }).action,
    'service_profile_manual_seeding_acquire',
  );
  assert.deepEqual(
    createServiceManualSeedingCloseRequest({
      profileId: 'contractor-portal',
      targetServiceId: 'odollo-contractor-portal',
      handoffId: 'handoff-seeding',
      pid: 4242,
    }),
    {
      action: 'service_profile_manual_seeding_close',
      profileId: 'contractor-portal',
      targetServiceId: 'odollo-contractor-portal',
      handoffId: 'handoff-seeding',
      pid: 4242,
    },
  );
  assert.equal(
    createServiceBrowserContaminationReportRequest().action,
    'service_browser_contamination_report',
  );
  const retirementPlanRequest = createServiceBrowserRetirementPlanRequest({
    browserId: 'browser-inert',
    expiresAt: '2026-08-29T00:00:00Z',
  });
  assert.equal(retirementPlanRequest.action, 'service_browser_retirement_plan');
  assert.equal(
    createServiceBrowserRetirementApplyRequest({ plan: { planId: 'plan-1' } }).action,
    'service_browser_retirement_apply',
  );
  assert.equal(routePoolRepairRequest.action, 'service_route_pool_repair');
  assert.deepEqual(routePoolRepairRequest.params, {
    apply: false,
    staleCheckouts: true,
    stalePendingAcquisitions: true,
    acquisitionLeaseId: 'lease-terminal',
    serviceState: {
      routePool: {},
    },
  });

  const viewerLeaseRequest = createServiceViewerLeaseRequest({
    serviceName: 'agent-browser-dashboard',
    routeId: 'route-a',
    viewerId: 'viewer-a',
    viewerName: 'Operator A',
    openMode: 'tile',
  });
  assert.equal(viewerLeaseRequest.action, 'service_viewer_lease_request');
  assert.deepEqual(viewerLeaseRequest.params, {
    routeId: 'route-a',
    viewerId: 'viewer-a',
    viewerName: 'Operator A',
    openMode: 'tile',
  });

  const controllerTakeoverRequest = createServiceControllerLeaseTakeoverRequest({
    serviceName: 'agent-browser-dashboard',
    routeId: 'route-a',
    viewerLeaseId: 'viewer-a',
    viewerId: 'operator-a',
  });
  assert.equal(controllerTakeoverRequest.action, 'service_controller_lease_takeover');
  assert.deepEqual(controllerTakeoverRequest.params, {
    routeId: 'route-a',
    viewerLeaseId: 'viewer-a',
    viewerId: 'operator-a',
  });
  const takeoverEnvelopeSchema = JSON.parse(readFileSync(
    new URL('../docs/dev/contracts/service-request.v1.schema.json', import.meta.url), 'utf8',
  ));
  assert.deepEqual(
    Object.keys(controllerTakeoverRequest).filter((field) => !Object.hasOwn(takeoverEnvelopeSchema.properties, field)),
    [],
    'takeover convenience fields must not become unknown HTTP envelope fields',
  );
  const takeoverInput = Object.freeze({
    serviceName: 'review', agentName: 'client', taskName: 'takeover',
    browserId: 'browser-a', sessionName: 'session-a', jobTimeoutMs: 20000,
    routeId: 'route-a', viewerLeaseId: 'lease-a', viewerId: 'viewer-a',
    viewerName: 'Operator', openMode: 'tile', expiresAt: '2026-09-06T12:00:00Z',
    params: Object.freeze({ routeId: 'overridden-route', extra: true }),
  });
  assert.deepEqual(createServiceControllerLeaseTakeoverRequest(takeoverInput), {
    action: 'service_controller_lease_takeover',
    serviceName: 'review', agentName: 'client', taskName: 'takeover',
    browserId: 'browser-a', sessionName: 'session-a', jobTimeoutMs: 20000,
    params: {
      browserId: 'browser-a', routeId: 'route-a', viewerLeaseId: 'lease-a',
      viewerId: 'viewer-a', viewerName: 'Operator', openMode: 'tile',
      expiresAt: '2026-09-06T12:00:00Z', extra: true,
    },
  });
  assert.deepEqual(takeoverInput.params, { routeId: 'overridden-route', extra: true });

  const viewerLeaseHeartbeatRequest = createServiceViewerLeaseHeartbeatRequest({
    serviceName: 'agent-browser-dashboard',
    viewerLeaseId: 'viewer-a',
    expiresAt: '2026-05-28T04:00:00Z',
  });
  assert.equal(viewerLeaseHeartbeatRequest.action, 'service_viewer_lease_heartbeat');
  assert.deepEqual(viewerLeaseHeartbeatRequest.params, {
    viewerLeaseId: 'viewer-a',
    expiresAt: '2026-05-28T04:00:00Z',
  });

  const viewerLeaseReleaseRequest = createServiceViewerLeaseReleaseRequest({
    serviceName: 'agent-browser-dashboard',
    viewerLeaseId: 'viewer-a',
  });
  assert.equal(viewerLeaseReleaseRequest.action, 'service_viewer_lease_release');
  assert.deepEqual(viewerLeaseReleaseRequest.params, { viewerLeaseId: 'viewer-a' });

  const remoteViewWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'checked_out',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
    },
  });
  await requestServiceRemoteViewRouteCheckout({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: remoteViewWorkflow.fetch,
    displayAllocationId: 'display-a',
    routeId: 'route-a',
  });
  assert.equal(remoteViewWorkflow.calls[0].body.action, 'service_remote_view_route_checkout');
  assert.deepEqual(remoteViewWorkflow.calls[0].body.params, {
    displayAllocationId: 'display-a',
    routeId: 'route-a',
  });

  const remoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'opened',
      handoffId: 'handoff-route-a',
      handoffUrl: 'https://agent-browser.example.test/remote-view/handoff-route-a',
      externalUrl: 'https://agent-browser.example.test/remote-view/handoff-route-a',
      providerExternalUrl: 'https://guac.example/#/client/route-a',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
      browserId: 'session:rdp-a',
      sessionName: 'rdp-a',
      serviceTabHandle: {
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        tabId: 'target:target-facebook',
        targetId: 'target-facebook',
        profileOrigin: 'agent_browser_owned',
        leaseHeartbeatExpected: true,
        traceFilter: {},
        valid: true,
      },
      tab: {
        targetId: 'target-facebook',
        profileId: 'last30days-facebook',
        url: 'https://www.facebook.com/',
      },
      operatorVisible: {
        state: 'ready',
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        routeId: 'route-a',
        displayAllocationId: 'display-a',
        displayName: ':11',
        target: {
          state: 'ready',
          targetId: 'target-facebook',
          url: 'https://www.facebook.com/',
          expectedUrl: 'https://www.facebook.com/',
          urlReadiness: 'ready',
          profileId: 'last30days-facebook',
        },
        components: {
          route: {
            state: 'ready',
            routeId: 'route-a',
            routePoolEntryId: 'pool-a',
          },
          display: {
            state: 'ready',
            displayAllocationId: 'display-a',
            displayName: ':11',
            contentState: 'browser_window_visible',
          },
          browser: {
            state: 'ready',
            browserId: 'session:rdp-a',
            sessionName: 'rdp-a',
            profileId: 'last30days-facebook',
          },
          tab: {
            state: 'ready',
            targetId: 'target-facebook',
            url: 'https://www.facebook.com/',
            expectedUrl: 'https://www.facebook.com/',
            urlReadiness: 'ready',
          },
          stream: {
            state: 'ready',
            provider: 'rdp_gateway',
          },
          guacamole: {
            state: 'ready',
            frameUrl: 'https://guac.example/#/client/route-a',
          },
        },
        proof: {
          state: 'ready',
          displayContent: {
            state: 'browser_window_visible',
          },
        },
      },
      browserBuildProof: {
        state: 'matched',
        requestedBrowserBuild: 'chromiumQ',
        selectedBrowserBuild: 'chromiumQ',
        actualExecutablePath: '/opt/chromium-stealthcdp/chrome',
      },
    },
  });
  const remoteViewOpenResponse = await requestServiceRemoteViewOpen({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: remoteViewOpenWorkflow.fetch,
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    displayAllocationId: 'display-a',
    routeId: 'route-a',
    routePoolEntry: {
      id: 'pool-a',
      routeId: 'route-a',
      frameUrl: 'https://guac.example/#/client/route-a',
    },
    routePool: [
      {
        id: 'pool-a',
        routeId: 'route-a',
      },
    ],
    viewStreamProvider: 'rdp_gateway',
    url: 'https://www.linkedin.com/',
  });
  assert.equal(getServiceRemoteViewOpenOperatorVisible(remoteViewOpenResponse)?.state, 'ready');
  assert.equal(
    getServiceRemoteViewHandoffUrl(remoteViewOpenResponse),
    'https://agent-browser.example.test/remote-view/handoff-route-a',
  );
  assert.equal(
    requireServiceRemoteViewHandoffUrl(remoteViewOpenResponse),
    'https://agent-browser.example.test/remote-view/handoff-route-a',
  );
  assert.equal(isServiceRemoteViewOpenOperatorVisibleReady(remoteViewOpenResponse), true);
  const remoteViewOpenSummary = summarizeServiceRemoteViewOpenProof(remoteViewOpenResponse);
  assert.equal(remoteViewOpenSummary.ready, true);
  assert.equal(remoteViewOpenSummary.routeId, 'route-a');
  assert.equal(remoteViewOpenSummary.tabId, 'target-facebook');
  assert.equal(remoteViewOpenSummary.profileId, 'last30days-facebook');
  assert.equal(remoteViewOpenSummary.serviceTabHandle?.targetId, 'target-facebook');
  assert.equal(remoteViewOpenSummary.visualProof, 'browser_window_visible');
  assert.equal(remoteViewOpenSummary.browserBuildState, 'matched');
  assert.equal(remoteViewOpenSummary.requestedBrowserBuild, 'chromiumQ');
  assert.equal(remoteViewOpenSummary.selectedBrowserBuild, 'chromiumQ');
  assert.equal(remoteViewOpenSummary.actualExecutablePath, '/opt/chromium-stealthcdp/chrome');
  assert.match(remoteViewOpenSummary.summary, /operatorVisible=ready/);
  assert.match(remoteViewOpenSummary.summary, /buildProof=matched/);
  assert.match(remoteViewOpenSummary.summary, /profile=last30days-facebook/);
  assert.equal(requireServiceRemoteViewOpenOperatorVisible(remoteViewOpenResponse)?.status, 'opened');
  assert.equal(remoteViewOpenWorkflow.calls[0].body.action, 'remote_view_open');
  assert.equal(remoteViewOpenWorkflow.calls[0].body.browserId, 'session:rdp-a');
  assert.equal(remoteViewOpenWorkflow.calls[0].body.sessionName, 'rdp-a');
  assert.equal(remoteViewOpenWorkflow.calls[0].body.allowInfrastructureOnlyReadiness, undefined);
  assert.deepEqual(remoteViewOpenWorkflow.calls[0].body.params, {
    browserId: 'session:rdp-a',
    sessionName: 'rdp-a',
    displayAllocationId: 'display-a',
    routeId: 'route-a',
    routePoolEntry: {
      id: 'pool-a',
      routeId: 'route-a',
      frameUrl: 'https://guac.example/#/client/route-a',
    },
    routePool: [
      {
        id: 'pool-a',
        routeId: 'route-a',
      },
    ],
    viewStreamProvider: 'rdp_gateway',
    url: 'https://www.linkedin.com/',
  });

  const handoffOnlyWorkflow = createFetchRecorder(remoteViewOpenResponse);
  const handoff = await requestServiceRemoteViewHandoff({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: handoffOnlyWorkflow.fetch,
    displayAllocationId: 'display-a',
    routeId: 'route-a',
    url: 'https://www.linkedin.com/',
  });
  assert.deepEqual(handoff, {
    handoffId: 'handoff-route-a',
    handoffUrl: 'https://agent-browser.example.test/remote-view/handoff-route-a',
  });

  for (const expiry of [null, 1_893_456_000_000]) {
    const withExpiry = structuredClone(remoteViewOpenResponse);
    withExpiry.data.handoffExpiresAtMs = expiry;
    const receipt = await requestServiceRemoteViewHandoff({
      baseUrl: 'http://127.0.0.1:4849',
      fetch: createFetchRecorder(withExpiry).fetch,
      displayAllocationId: 'display-a', routeId: 'route-a', url: 'https://synthetic.example/',
      includeExpiry: true,
    });
    assert.deepEqual(receipt, { ...handoff, handoffExpiresAtMs: expiry });
  }

  const researchGovHandle = {
    browserId: 'session:research-gov-nsf',
    sessionName: 'handoff-research-gov',
    tabId: 'target:research-gov',
    targetId: 'research-gov-target',
    url: 'https://www.research.gov/research-web/',
    title: 'Research.gov',
    profileId: 'research-gov-nsf',
    profileOrigin: 'agent_browser_owned',
    leaseId: 'handoff-research-gov',
    leaseState: 'shared',
    cleanupPolicy: 'close_tabs',
    leaseHeartbeatExpected: true,
    ownerSessionId: 'handoff-research-gov',
    jobId: null,
    traceFilter: {
      browserId: 'session:research-gov-nsf',
      profileId: 'research-gov-nsf',
      sessionId: 'handoff-research-gov',
      serviceName: 'research-gov-operator',
      agentName: 'codex',
      taskName: 'prepare-nsf-proposal',
    },
    valid: true,
    staleReason: null,
  };
  assert.deepEqual(
    deriveServiceRemoteViewHandoffResumeIntent({
      success: true,
      data: {
        status: 'ready',
        handoffId: 'r580584',
        handoffUrl: 'https://agent-browser.example.test/remote-view/r580584',
        providerExternalUrl: 'https://guac.example/#/client/research-gov',
        browserId: 'session:research-gov-nsf',
        sessionName: 'handoff-research-gov',
        targetId: 'research-gov-target',
        tab: {
          profileId: 'research-gov-nsf',
          serviceTabHandle: researchGovHandle,
        },
      },
    }),
    {
      serviceName: 'research-gov-operator',
      agentName: 'codex',
      taskName: 'prepare-nsf-proposal',
      browserId: 'session:research-gov-nsf',
      sessionName: 'handoff-research-gov',
      runtimeProfile: 'research-gov-nsf',
      targetId: 'research-gov-target',
      url: 'https://www.research.gov/research-web/',
      serviceTabHandle: researchGovHandle,
    },
  );
  assert.throws(
    () =>
      deriveServiceRemoteViewHandoffResumeIntent({
        success: true,
        data: {
          serviceTabHandle: {
            ...researchGovHandle,
            traceFilter: {
              ...researchGovHandle.traceFilter,
              taskName: null,
            },
          },
        },
      }),
    /durable handoff resume intent is missing taskName/,
  );
  assert.throws(
    () =>
      deriveServiceRemoteViewHandoffResumeIntent({
        success: true,
        data: {
          serviceTabHandle: {
            ...researchGovHandle,
            valid: false,
            staleReason: 'target_missing',
          },
        },
      }),
    /service tab handle is stale: target_missing/,
  );

  const originalLaunch = createFetchRecorder({
    success: true,
    data: {
      status: 'launch_readback',
      launchStatus: 'pending',
      requestId: 'open-accounting-1',
      ownerRequestId: 'original-job',
      replayed: true,
    },
  });
  const originalLaunchResponse = await requestServiceRemoteViewOpen({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: originalLaunch.fetch,
    profileId: 'accounting',
    openRequestId: 'open-accounting-1',
  });
  assert.equal(originalLaunch.calls[0].body.openRequestId, 'open-accounting-1');
  assert.equal(originalLaunchResponse.data.ownerRequestId, 'original-job');
  assert.equal(isServiceRemoteViewOpenOperatorVisibleReady(originalLaunchResponse), false);

  const rawOnlyRemoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-raw-only',
      displayAllocationId: 'display-raw-only',
      frameUrl: 'https://guac.example/#/client/raw-only',
      providerExternalUrl: 'https://guac.example/#/client/raw-only',
      operatorVisible: { state: 'ready' },
    },
  });
  await assert.rejects(
    () => requestServiceRemoteViewOpen({
      baseUrl: 'http://127.0.0.1:4849',
      fetch: rawOnlyRemoteViewOpenWorkflow.fetch,
      displayAllocationId: 'display-raw-only',
      routeId: 'route-raw-only',
    }),
    /remote-view open response is missing a durable handoff URL/,
  );
  await requestServiceRemoteViewOpen({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: rawOnlyRemoteViewOpenWorkflow.fetch,
    displayAllocationId: 'display-raw-only',
    routeId: 'route-raw-only',
    allowRawProviderUrl: true,
  });
  assert.equal(rawOnlyRemoteViewOpenWorkflow.calls[1].body.allowRawProviderUrl, undefined);

  const wrongTabSummary = summarizeServiceRemoteViewOpenProof({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
      browserId: 'session:rdp-a',
      sessionName: 'rdp-a',
      operatorVisible: {
        state: 'wrong_tab',
        routeId: 'route-a',
        displayAllocationId: 'display-a',
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        target: {
          state: 'wrong_tab',
          targetId: 'target-linkedin',
          url: 'https://www.linkedin.com/',
          expectedUrl: 'https://www.facebook.com/',
          urlReadiness: 'wrong_tab',
          profileId: 'last30days-facebook',
        },
        components: {
          display: {
            state: 'ready',
            contentState: 'browser_window_visible',
          },
          tab: {
            state: 'wrong_tab',
            targetId: 'target-linkedin',
            url: 'https://www.linkedin.com/',
            expectedUrl: 'https://www.facebook.com/',
            urlReadiness: 'wrong_tab',
          },
        },
        proof: {
          state: 'ready',
          displayContent: { state: 'browser_window_visible' },
        },
      },
    },
  });
  assert.equal(wrongTabSummary.ready, false);
  assert.equal(wrongTabSummary.state, 'wrong_tab');
  assert.equal(wrongTabSummary.tabId, 'target-linkedin');
  assert.equal(wrongTabSummary.profileId, 'last30days-facebook');
  assert.equal(wrongTabSummary.visualProof, 'browser_window_visible');
  assert.equal(wrongTabSummary.failureReason, 'wrong_tab');
  assert.match(wrongTabSummary.summary, /reason=wrong_tab/);

  const guacamoleUnavailableSummary = summarizeServiceRemoteViewOpenProof({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
      browserId: 'session:rdp-a',
      sessionName: 'rdp-a',
      operatorVisible: {
        state: 'guacamole_route_unavailable',
        routeId: 'route-a',
        displayAllocationId: 'display-a',
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        target: {
          state: 'ready',
          targetId: 'target-facebook',
          url: 'https://www.facebook.com/',
          expectedUrl: 'https://www.facebook.com/',
          urlReadiness: 'ready',
          profileId: 'last30days-facebook',
        },
        components: {
          display: {
            state: 'ready',
            contentState: 'browser_window_visible',
          },
          tab: {
            state: 'ready',
            targetId: 'target-facebook',
            url: 'https://www.facebook.com/',
            expectedUrl: 'https://www.facebook.com/',
            urlReadiness: 'ready',
          },
          guacamole: {
            state: 'guacamole_route_unavailable',
            readinessState: 'failed',
            reason: 'local_embed_not_ready',
            hasRouteUrl: false,
          },
        },
        proof: {
          state: 'ready',
          displayContent: { state: 'browser_window_visible' },
        },
      },
    },
  });
  assert.equal(guacamoleUnavailableSummary.ready, false);
  assert.equal(guacamoleUnavailableSummary.state, 'guacamole_route_unavailable');
  assert.equal(guacamoleUnavailableSummary.tabId, 'target-facebook');
  assert.equal(guacamoleUnavailableSummary.profileId, 'last30days-facebook');
  assert.equal(guacamoleUnavailableSummary.visualProof, 'browser_window_visible');
  assert.equal(guacamoleUnavailableSummary.failureReason, 'guacamole_route_unavailable');
  assert.match(guacamoleUnavailableSummary.summary, /reason=guacamole_route_unavailable/);

  const cdpTargetUnavailableSummary = summarizeServiceRemoteViewOpenProof({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
      browserId: 'session:rdp-a',
      sessionName: 'rdp-a',
      operatorVisible: {
        state: 'cdp_target_unavailable',
        routeId: 'route-a',
        displayAllocationId: 'display-a',
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        target: {
          state: 'cdp_target_unavailable',
          url: 'https://www.facebook.com/',
          expectedUrl: 'https://www.facebook.com/',
          urlReadiness: 'ready',
          profileId: 'last30days-facebook',
        },
        components: {
          display: {
            state: 'ready',
            contentState: 'browser_window_visible',
          },
          tab: {
            state: 'cdp_target_unavailable',
            url: 'https://www.facebook.com/',
            expectedUrl: 'https://www.facebook.com/',
            urlReadiness: 'ready',
          },
          guacamole: {
            state: 'ready',
            frameUrl: 'https://guac.example/#/client/route-a',
          },
        },
        proof: {
          state: 'ready',
          displayContent: { state: 'browser_window_visible' },
        },
      },
    },
  });
  assert.equal(cdpTargetUnavailableSummary.ready, false);
  assert.equal(cdpTargetUnavailableSummary.state, 'cdp_target_unavailable');
  assert.equal(cdpTargetUnavailableSummary.tabId, null);
  assert.equal(cdpTargetUnavailableSummary.profileId, 'last30days-facebook');
  assert.equal(cdpTargetUnavailableSummary.visualProof, 'browser_window_visible');
  assert.equal(cdpTargetUnavailableSummary.failureReason, 'cdp_target_unavailable');
  assert.match(cdpTargetUnavailableSummary.summary, /reason=cdp_target_unavailable/);

  const staleRouteRecordSummary = summarizeServiceRemoteViewOpenProof({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-a',
      displayAllocationId: 'display-a',
      browserId: 'session:rdp-a',
      sessionName: 'rdp-a',
      operatorVisible: {
        state: 'stale_route_record',
        routeId: 'route-a',
        displayAllocationId: 'display-a',
        browserId: 'session:rdp-a',
        sessionName: 'rdp-a',
        target: {
          state: 'ready',
          targetId: 'target-facebook',
          url: 'https://www.facebook.com/',
          expectedUrl: 'https://www.facebook.com/',
          urlReadiness: 'ready',
          profileId: 'last30days-facebook',
        },
        components: {
          route: {
            state: 'stale_route_record',
            routeId: 'route-a',
            routePoolEntryId: 'pool-a',
            routePoolEntryState: 'checked_out',
            currentRouteAllocationId: 'route-missing',
          },
          display: {
            state: 'ready',
            contentState: 'browser_window_visible',
          },
          tab: {
            state: 'ready',
            targetId: 'target-facebook',
            url: 'https://www.facebook.com/',
            expectedUrl: 'https://www.facebook.com/',
            urlReadiness: 'ready',
          },
          guacamole: {
            state: 'ready',
            frameUrl: 'https://guac.example/#/client/route-a',
          },
        },
        proof: {
          state: 'ready',
          displayContent: { state: 'browser_window_visible' },
        },
      },
    },
  });
  assert.equal(staleRouteRecordSummary.ready, false);
  assert.equal(staleRouteRecordSummary.state, 'stale_route_record');
  assert.equal(staleRouteRecordSummary.tabId, 'target-facebook');
  assert.equal(staleRouteRecordSummary.profileId, 'last30days-facebook');
  assert.equal(staleRouteRecordSummary.visualProof, 'browser_window_visible');
  assert.equal(staleRouteRecordSummary.failureReason, 'stale_route_record');
  assert.match(staleRouteRecordSummary.summary, /reason=stale_route_record/);

  const terminalOnlyRemoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-terminal',
      displayAllocationId: 'display-terminal',
      operatorVisible: {
        state: 'terminal_only',
        routeId: 'route-terminal',
        displayAllocationId: 'display-terminal',
        proof: {
          displayContent: {
            state: 'terminal_only',
          },
        },
      },
    },
  });
  await assert.rejects(
    () =>
      requestServiceRemoteViewOpen({
        baseUrl: 'http://127.0.0.1:4849',
        fetch: terminalOnlyRemoteViewOpenWorkflow.fetch,
        displayAllocationId: 'display-terminal',
        routeId: 'route-terminal',
        url: 'https://www.facebook.com/',
      }),
    /remote-view open response is not operator-visible: .*operatorVisible=terminal_only.*proof=terminal_only/,
  );

  const missingProofRemoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-missing-proof',
      displayAllocationId: 'display-missing-proof',
    },
  });
  await assert.rejects(
    () =>
      requestServiceRemoteViewOpen({
        baseUrl: 'http://127.0.0.1:4849',
        fetch: missingProofRemoteViewOpenWorkflow.fetch,
        displayAllocationId: 'display-missing-proof',
        routeId: 'route-missing-proof',
        url: 'https://www.facebook.com/',
      }),
    /remote-view open response is not operator-visible: .*operatorVisible=missing/,
  );

  const dryRunRemoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'planned',
      dryRun: true,
      routeId: 'route-dry-run',
      displayAllocationId: 'display-dry-run',
      operatorVisible: {
        state: 'not_checked',
      },
    },
  });
  await requestServiceRemoteViewOpen({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: dryRunRemoteViewOpenWorkflow.fetch,
    displayAllocationId: 'display-dry-run',
    routeId: 'route-dry-run',
    dryRun: true,
  });

  const infrastructureOnlyRemoteViewOpenWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'opened',
      routeId: 'route-infra',
      displayAllocationId: 'display-infra',
      operatorVisible: {
        state: 'not_checked',
      },
    },
  });
  await requestServiceRemoteViewOpen({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: infrastructureOnlyRemoteViewOpenWorkflow.fetch,
    displayAllocationId: 'display-infra',
    routeId: 'route-infra',
    allowInfrastructureOnlyReadiness: true,
  });
  assert.equal(
    infrastructureOnlyRemoteViewOpenWorkflow.calls[0].body.allowInfrastructureOnlyReadiness,
    undefined,
  );

  const routePoolRepairWorkflow = createFetchRecorder({
    success: true,
    data: {
      repaired: false,
      dryRun: true,
      candidateCounts: {
        staleCheckouts: 1,
        total: 1,
      },
      repairedCounts: {
        staleCheckouts: 0,
        total: 0,
      },
    },
  });
  await requestServiceRoutePoolRepair({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: routePoolRepairWorkflow.fetch,
    apply: false,
    staleCheckouts: true,
    stalePendingAcquisitions: true,
    acquisitionLeaseId: 'lease-terminal',
  });
  assert.equal(routePoolRepairWorkflow.calls[0].body.action, 'service_route_pool_repair');
  assert.deepEqual(routePoolRepairWorkflow.calls[0].body.params, {
    apply: false,
    staleCheckouts: true,
    stalePendingAcquisitions: true,
    acquisitionLeaseId: 'lease-terminal',
  });

  for (const [request, action] of [
    [requestServiceManualSeedingAcquire, 'service_profile_manual_seeding_acquire'],
    [requestServiceManualSeedingClose, 'service_profile_manual_seeding_close'],
    [requestServiceProfilePolicyMutation, 'service_profile_policy_mutate'],
    [requestServiceProfileTabEviction, 'service_profile_tab_evict'],
    [requestServiceBrowserContaminationReport, 'service_browser_contamination_report'],
    [requestServiceBrowserRetirementPlan, 'service_browser_retirement_plan'],
    [requestServiceBrowserRetirementApply, 'service_browser_retirement_apply'],
  ]) {
    const workflow = createFetchRecorder({ success: true, data: {} });
    const options = action === 'service_profile_manual_seeding_acquire'
        ? { profileId: 'contractor-portal', targetServiceId: 'odollo-contractor-portal' }
      : action === 'service_profile_manual_seeding_close'
        ? { profileId: 'contractor-portal', targetServiceId: 'odollo-contractor-portal', handoffId: 'handoff-seeding', pid: 4242 }
        : action === 'service_profile_policy_mutate'
          ? { profileId: 'research-gov', expectedRevision: 7, mode: 'shared-local', preset: 'participant' }
          : action === 'service_profile_tab_evict'
            ? { authorizationId: 'profile-eviction:7', tabId: 'tab:stale' }
        : action === 'service_browser_retirement_plan'
          ? { browserId: 'browser-inert', expiresAt: '2026-08-29T00:00:00Z' }
          : action === 'service_browser_retirement_apply'
            ? { plan: { planId: 'plan-1' } }
            : {};
    await request({
      baseUrl: 'http://127.0.0.1:4849',
      fetch: workflow.fetch,
      ...options,
    });
    assert.equal(workflow.calls[0].body.action, action);
  }

  const viewerWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'viewer_connected',
      routeId: 'route-a',
      viewerLeaseId: 'viewer-a',
    },
  });
  await requestServiceViewerLease({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: viewerWorkflow.fetch,
    routeId: 'route-a',
    viewerId: 'viewer-a',
  });
  assert.equal(viewerWorkflow.calls[0].body.action, 'service_viewer_lease_request');

  const heartbeatWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'viewer_heartbeat',
      viewerLeaseId: 'viewer-a',
    },
  });
  await heartbeatServiceViewerLease({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: heartbeatWorkflow.fetch,
    viewerLeaseId: 'viewer-a',
  });
  assert.equal(heartbeatWorkflow.calls[0].body.action, 'service_viewer_lease_heartbeat');

  const takeoverWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'controller_taken',
      routeId: 'route-a',
      viewerLeaseId: 'viewer-a',
    },
  });
  await takeoverServiceControllerLease({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: takeoverWorkflow.fetch,
    routeId: 'route-a',
    viewerLeaseId: 'viewer-a',
  });
  assert.equal(
    takeoverWorkflow.calls[0].body.action,
    'service_controller_lease_takeover',
  );

  const releaseWorkflow = createFetchRecorder({
    success: true,
    data: {
      status: 'released',
      viewerLeaseId: 'viewer-a',
    },
  });
  await releaseServiceViewerLease({
    baseUrl: 'http://127.0.0.1:4849',
    fetch: releaseWorkflow.fetch,
    viewerLeaseId: 'viewer-a',
  });
  assert.equal(releaseWorkflow.calls[0].body.action, 'service_viewer_lease_release');

  console.log('Service request client helper tests passed');
}

main().catch((err) => {
  console.error(err?.stack || err?.message || String(err));
  process.exit(1);
});

const nestedFailure760 = {code:'browser_task_operation_outcome_uncertain',effectState:'effect_uncertain',retryDisposition:'inspect_before_retry',recommendedAction:'Inspect the original operation',reuseAllowed:false,occurrenceId:'failure-original-760'};
const nestedRefusal = {success:true, data:{ok:false, failure:nestedFailure760}};
assert.equal(getServiceFailureRecourse(nestedRefusal), nestedFailure760);
assert.throws(()=>requireServiceRequestSuccess(nestedRefusal), error=>error.failure===nestedFailure760);

assert.throws(()=>createServiceRequest({action:'not-supported'}),error=>error instanceof TypeError&&error.message==='Unsupported service request action: not-supported'&&error.code==='client_argument_invalid'&&error.recovery.owningFunction==='createServiceRequest'&&error.recovery.effectState==='not_dispatched_by_this_validation'&&error.logging.state==='not_attempted'&&error.logging.ownerJournal.state==='not_attempted'&&error.logging.ownerOccurrenceId===null);
assert.throws(()=>requireServiceTabHandle({success:true,data:{}}),error=>error instanceof TypeError&&error.code!=='client_argument_invalid','owner response failure must not become invalid arguments');

assert.throws(()=>requireServiceTabHandle({success:true,data:{},failure:nestedFailure760}),error=>error instanceof TypeError&&error.code===nestedFailure760.code&&error.failure===nestedFailure760&&error.occurrenceId==='failure-original-760'&&error.recovery.recipe==='serviceTabHandleReadback');
assert.throws(()=>requireServiceRemoteViewHandoffUrl({success:true,data:{}}),error=>error.code==='client_service_handoff_url_missing'&&error.recovery.recipe==='serviceDurableHandoffReadback');

const {clientRecoveryFor,clientFailureError,withClientErrorRecovery,withClientResultRecovery}=await import('../packages/client/src/client-recovery.js');
const knownLocal760=clientRecoveryFor('client_argument_invalid',{source:'packages/client/src/service-request.js',owningFunction:'createServiceRequest'});
assert.equal(knownLocal760.coverage,'registered');assert.equal(knownLocal760.inspect.interface,'caller_error');assert.equal(knownLocal760.automaticExecutionAllowed,false);
const unknownLocal760=clientRecoveryFor('future_client_failure',{source:'client.js',owningFunction:'run',password:'private-canary-760',response:{secret:'private-canary-760'}});
assert.equal(unknownLocal760.coverage,'unknown');assert.equal(unknownLocal760.automaticExecutionAllowed,false);assert.ok(!JSON.stringify(unknownLocal760).includes('private-canary-760'));assert.equal(unknownLocal760.packet.code,'future_client_failure');

const localLoggingFailure=clientFailureError('client_argument_invalid');
assert.equal(localLoggingFailure.logging.state,'not_attempted');
assert.equal(localLoggingFailure.logging.ownerOccurrenceId,null);
assert.equal(localLoggingFailure.clientRecovery.logging.ownerJournal.state,'unavailable');
const unavailableLogging=withClientErrorRecovery(new TypeError('local'),{},'client_argument_invalid');
assert.equal(unavailableLogging.logging.state,'unavailable');
assert.equal(unavailableLogging.logging.ownerOccurrenceId,null);
const actualOwnerLogging={state:'durable_pending',projection:'asynchronous'};
const actualOwnerFailure={...nestedFailure760,occurrenceId:'actual-occurrence',logging:actualOwnerLogging};
const withOwnerLogging=withClientErrorRecovery(Object.assign(new Error('original'),{failure:actualOwnerFailure}));
assert.equal(withOwnerLogging.logging,actualOwnerLogging);
assert.equal(withOwnerLogging.failure,actualOwnerFailure);
const originalResult=withClientResultRecovery({status:'waiting',reason:'auth_unavailable',failure:actualOwnerFailure});
assert.equal(originalResult.logging,actualOwnerLogging);
assert.equal(originalResult.failure.effectState,'effect_uncertain');
assert.throws(()=>requireServiceRequestSuccess({success:false,failure:actualOwnerFailure}),error=>error.failure===actualOwnerFailure&&error.failure.logging===actualOwnerLogging);

assert.throws(()=>requireServiceTabHandle({success:false,failure:actualOwnerFailure}),error=>error.logging===actualOwnerLogging&&error.failure===actualOwnerFailure);
const frozenOriginal=Object.freeze(Object.assign(new TypeError('immutable original'),{failure:actualOwnerFailure}));
const frozenProjected=withClientErrorRecovery(frozenOriginal,{},'client_argument_invalid');
assert(frozenProjected instanceof TypeError);
assert.equal(frozenProjected.message,'immutable original');
assert.equal(frozenProjected.failure,actualOwnerFailure);
assert.equal(frozenProjected.logging,actualOwnerLogging);

// Auth446: transport failure retains the original request and actionable recourse.
const parentUnavailable=withClientResultRecovery({status:'waiting',reasonCode:'auth_parent_unavailable',requestId:'original-auth-446'});
assert.equal(parentUnavailable.reasonCode,'auth_parent_unavailable');
assert.equal(parentUnavailable.clientRecovery.coverage,'registered');
assert.equal(parentUnavailable.clientRecovery.evidenceClass,'unavailable');
assert.deepEqual(parentUnavailable.clientRecovery.inspect.arguments,['inspect_credential_request',{requestId:'original-auth-446'}]);
assert.deepEqual(parentUnavailable.clientRecovery.remediation[0].arguments,['receive_credential_approval',{requestId:'original-auth-446'}]);
assert.equal(parentUnavailable.clientRecovery.automaticExecutionAllowed,false);
assert.equal(clientRecoveryFor('auth_parent_unavailable').bindingState,'requires_caller_binding');
