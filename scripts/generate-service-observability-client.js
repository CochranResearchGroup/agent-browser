#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, '..');
const check = process.argv.includes('--check');

const schemas = {
  statusResponse: readSchema('service-status-response.v1.schema.json'),
  profile: readSchema('service-profile-record.v1.schema.json'),
  profilesResponse: readSchema('service-profiles-response.v1.schema.json'),
  profileAllocationResponse: readSchema('service-profile-allocation-response.v1.schema.json'),
  profileReadinessResponse: readSchema('service-profile-readiness-response.v1.schema.json'),
  profileDiagnosisResponse: readSchema('service-profile-diagnosis-response.v1.schema.json'),
  profileSeedingHandoffResponse: readSchema('service-profile-seeding-handoff-response.v1.schema.json'),
  profileLookupResponse: readSchema('service-profile-lookup-response.v1.schema.json'),
  accessPlanResponse: readSchema('service-access-plan-response.v1.schema.json'),
  browserCapabilityRegistry: readSchema('service-browser-capability-registry.v1.schema.json'),
  browserCapabilityPreflightResponse: readSchema(
    'service-browser-capability-preflight-response.v1.schema.json',
  ),
  browser: readSchema('service-browser-record.v1.schema.json'),
  browsersResponse: readSchema('service-browsers-response.v1.schema.json'),
  displayAllocation: readSchema('service-display-allocation-record.v1.schema.json'),
  displayAllocationsResponse: readSchema('service-display-allocations-response.v1.schema.json'),
  remoteViewRoute: readSchema('service-remote-view-route-record.v1.schema.json'),
  remoteViewRoutesResponse: readSchema('service-remote-view-routes-response.v1.schema.json'),
  routePoolEntry: readSchema('service-route-pool-entry-record.v1.schema.json'),
  routePoolResponse: readSchema('service-route-pool-response.v1.schema.json'),
  viewerLease: readSchema('service-viewer-lease-record.v1.schema.json'),
  viewerLeasesResponse: readSchema('service-viewer-leases-response.v1.schema.json'),
  session: readSchema('service-session-record.v1.schema.json'),
  sessionsResponse: readSchema('service-sessions-response.v1.schema.json'),
  tab: readSchema('service-tab-record.v1.schema.json'),
  tabsResponse: readSchema('service-tabs-response.v1.schema.json'),
  monitor: readSchema('service-monitor-record.v1.schema.json'),
  monitorsResponse: readSchema('service-monitors-response.v1.schema.json'),
  sitePolicy: readSchema('service-site-policy-record.v1.schema.json'),
  sitePoliciesResponse: readSchema('service-site-policies-response.v1.schema.json'),
  provider: readSchema('service-provider-record.v1.schema.json'),
  providersResponse: readSchema('service-providers-response.v1.schema.json'),
  challenge: readSchema('service-challenge-record.v1.schema.json'),
  challengesResponse: readSchema('service-challenges-response.v1.schema.json'),
  reconcileResponse: readSchema('service-reconcile-response.v1.schema.json'),
  requestProvenance: readSchema('service-request-provenance.v1.schema.json'),
  terminalOutcome: readSchema('service-terminal-outcome.v1.schema.json'),
  job: readSchema('service-job-record.v1.schema.json'),
  jobsResponse: readSchema('service-jobs-response.v1.schema.json'),
  incident: readSchema('service-incident-record.v1.schema.json'),
  incidentsResponse: readSchema('service-incidents-response.v1.schema.json'),
  incidentActivityResponse: readSchema('service-incident-activity-response.v1.schema.json'),
  event: readSchema('service-event-record.v1.schema.json'),
  eventsResponse: readSchema('service-events-response.v1.schema.json'),
  traceResponse: readSchema('service-trace-response.v1.schema.json'),
};

const generatedJsPath = path.join(repoRoot, 'packages/client/src/service-observability.generated.js');
const generatedTypesPath = path.join(repoRoot, 'packages/client/src/service-observability.generated.d.ts');

const constants = {
  SERVICE_JOB_STATES: enumValues(schemas.job, ['properties', 'state', 'enum']),
  SERVICE_JOB_PRIORITIES: enumValues(schemas.job, ['properties', 'priority', 'enum']),
  SERVICE_JOB_CONTROL_PLANE_MODES: enumValues(schemas.job, [
    'properties',
    'controlPlaneMode',
    'enum',
  ]),
  SERVICE_NAMING_WARNINGS: enumValues(schemas.job, [
    'properties',
    'namingWarnings',
    'items',
    'enum',
  ]),
  SERVICE_INCIDENT_STATES: enumValues(schemas.incident, ['properties', 'state', 'enum']),
  SERVICE_INCIDENT_SEVERITIES: enumValues(schemas.incident, ['properties', 'severity', 'enum']),
  SERVICE_INCIDENT_ESCALATIONS: enumValues(schemas.incident, ['properties', 'escalation', 'enum']),
  SERVICE_INCIDENT_HANDLING_STATES: enumValues(schemas.incidentsResponse, [
    'properties',
    'filters',
    'properties',
    'handlingState',
    'enum',
  ]).filter((value) => value !== null),
  SERVICE_EVENT_KINDS: enumValues(schemas.event, ['properties', 'kind', 'enum']),
  SERVICE_BROWSER_HEALTH_STATES: enumValues(schemas.event, [
    'properties',
    'currentHealth',
    'oneOf',
    '0',
    'enum',
  ]),
};

writeGenerated(generatedJsPath, renderGeneratedJs());
writeGenerated(generatedTypesPath, renderGeneratedTypes());

function readSchema(fileName) {
  const filePath = path.join(repoRoot, 'docs/dev/contracts', fileName);
  return JSON.parse(fs.readFileSync(filePath, 'utf8'));
}

function enumValues(schema, pathParts) {
  let value = schema;
  for (const part of pathParts) {
    value = value?.[part];
  }
  if (!Array.isArray(value)) {
    throw new Error(`Missing enum at ${pathParts.join('.')}`);
  }
  return value;
}

function writeGenerated(filePath, content) {
  if (check) {
    const existing = fs.existsSync(filePath) ? fs.readFileSync(filePath, 'utf8') : '';
    if (existing !== content) {
      console.error(`${path.relative(repoRoot, filePath)} is stale. Run pnpm generate:service-client.`);
      process.exitCode = 1;
    }
    return;
  }

  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, content);
}

function renderGeneratedJs() {
  return `${generatedHeader()}${Object.entries(constants)
    .map(([name, value]) => `export const ${name} = ${JSON.stringify(value, null, 2)};`)
    .join('\n\n')}
`;
}

function renderGeneratedTypes() {
  return `${generatedHeader()}${stringUnionType('ServiceJobState', constants.SERVICE_JOB_STATES)}
${stringUnionType('ServiceJobPriority', constants.SERVICE_JOB_PRIORITIES)}
${stringUnionType('ServiceJobControlPlaneMode', constants.SERVICE_JOB_CONTROL_PLANE_MODES)}
${stringUnionType('ServiceNamingWarning', constants.SERVICE_NAMING_WARNINGS)}
${stringUnionType('ServiceIncidentState', constants.SERVICE_INCIDENT_STATES)}
${stringUnionType('ServiceIncidentSeverity', constants.SERVICE_INCIDENT_SEVERITIES)}
${stringUnionType('ServiceIncidentEscalation', constants.SERVICE_INCIDENT_ESCALATIONS)}
${stringUnionType('ServiceIncidentHandlingState', constants.SERVICE_INCIDENT_HANDLING_STATES)}
${stringUnionType('ServiceEventKind', constants.SERVICE_EVENT_KINDS)}
${stringUnionType('ServiceBrowserHealthState', constants.SERVICE_BROWSER_HEALTH_STATES)}

export type ServiceFailureAxis = 'request' | 'service_state' | 'lifecycle_owner' | 'profile_lease' | 'profile_access' | 'presentation' | 'unknown';
export type ServiceFailurePhase = 'ingress_validation' | 'process_mutex_wait' | 'file_lock_wait' | 'launch_admission' | 'child_admission' | 'commit' | 'finalize' | 'unknown';
export type ServiceEffectState = 'no_effect' | 'effect_uncertain' | 'verified_effect';
export type ServiceRetryDisposition = 'do_not_retry' | 'inspect_before_retry' | 'retry_download_with_warning' | 'retry_same_request' | 'refresh_access_plan';

export interface ServiceFailureRecourse {
  occurrenceId?: string;
  logging?: { state: "durable_pending" | "failed"; projection?: string; code?: string };
  schemaVersion: 'agent-browser.service-failure-recourse.v1' | string;
  code: string;
  axis: ServiceFailureAxis;
  phase: ServiceFailurePhase;
  effectState: ServiceEffectState;
  retryDisposition: ServiceRetryDisposition;
  recommendedAction: string;
  reuseAllowed: boolean;
  subject: Record<string, unknown> | null;
  missingPermission: string | null;
  executableNextAction: Record<string, unknown> | null;
  waitMs?: number | null;
  holderOperation?: string | null;
  recoveryPlan?: Record<string, unknown> | null;
  recoveryRegistry?: Record<string, unknown> | null;
  jobId?: string | null;
  traceId?: string | null;
  safeNextActions?: string[];
  hardStops?: string[];
  [key: string]: unknown;
}

export type ServiceIdentityAssurance =
  | 'self-declared'
  | 'authenticated-ingress'
  | 'registered-capability'
  | 'operator'
  | 'unknown';

export interface ServiceRequestProvenance {
  schemaVersion: 'agent-browser.service-request-provenance.v1';
  requestId: string;
  jobId: string;
  traceId: string | null;
  causedByRequestId: string | null;
  clientSubjectId: string | null;
  identityAssurance: ServiceIdentityAssurance;
  connectionInstanceId: string | null;
  runtimeEnvironmentId: string | null;
  runtimeLaneId: string | null;
  profileId: string | null;
  profileResourceKey: string | null;
  browserId: string | null;
  sessionId: string | null;
  tabId: string | null;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  action: string;
  policyRevision: number | null;
  accessDecisionId: string | null;
}

export type ServiceTerminalState = 'succeeded' | 'failed' | 'cancelled' | 'timed_out' | 'rejected';
export type ServiceTerminalPhase =
  | 'ingress'
  | 'queue_admission'
  | 'scheduler_admission'
  | 'dispatch'
  | 'execution'
  | 'commit'
  | 'finalize';

export interface ServiceTerminalOutcome {
  schemaVersion: 'agent-browser.service-terminal-outcome.v1';
  state: ServiceTerminalState;
  phase: ServiceTerminalPhase;
  effectState: ServiceEffectState;
  retryDisposition: ServiceRetryDisposition;
  failure: ServiceFailureRecourse | null;
  provenance: ServiceRequestProvenance;
  completedAt: string;
}

export interface ServiceJobRecord {
  id: string;
  action: string;
  provenance: ServiceRequestProvenance;
  terminalOutcome: ServiceTerminalOutcome | null;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  targetServiceId: string | null;
  siteId: string | null;
  loginId: string | null;
  targetServiceIds: string[];
  namingWarnings: ServiceNamingWarning[];
  hasNamingWarning: boolean;
  controlPlaneMode: ServiceJobControlPlaneMode;
  lifecycleOnly: boolean;
  displayIsolation?: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string | null;
  requestedDisplayAllocationId?: string | null;
  displayAllocationId?: string | null;
  requestedRemoteViewRouteId?: string | null;
  remoteViewRouteId?: string | null;
  routePoolEntryId?: string | null;
  viewerLeaseId?: string | null;
  controllerLeaseId?: string | null;
  target: unknown;
  owner: unknown;
  state: ServiceJobState;
  priority: ServiceJobPriority;
  submittedAt: string | null;
  startedAt: string | null;
  completedAt: string | null;
  timeoutMs: number | null;
  result: unknown;
  error: string | null;
  failure?: ServiceFailureRecourse | null;
  deadlineEvidence?: {state: "unqualified_legacy_start"; automaticTerminalization: false; nextAction: Record<string, unknown>; resumeCondition: string};
  [key: string]: unknown;
}

export interface ServiceProfileRecord {
  id: string;
  name: string;
  description: string | null;
  aliases: string[];
  origins: string[];
  loginIds: string[];
  accountLabels: string[];
  /** Intended metadata, never login verification. */
  siteAssociations: { sitePolicyId: string; account: string; organization: string }[];
  siteAssociationsUpdatedAt: string | null;
  profileOrigin: 'agent_browser_owned' | 'external_byop' | 'external_observed' | string;
  profileClass: 'default' | 'managed_one_time' | 'durable_named' | 'operator_supplied' | string;
  accessPolicy: ServiceProfileAccessPolicy | null;
  userDataDir: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  targetServiceIds: string[];
  authenticatedServiceIds: string[];
  accountIds: string[];
  sharedServiceIds: string[];
  targetReadiness: ServiceProfileTargetReadiness[];
  registration: ServiceProfileRegistration | null;
  browserCompatibilityEvidence: ServiceProfileBrowserCompatibilityEvidence[];
  [key: string]: unknown;
}

export interface ServiceProfileRegistration {
  serviceName: string | null;
  agentName: string | null;
  targetServiceIds: string[];
  accountIds: string[];
  registeredAt: string | null;
  source: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileBrowserCompatibilityEvidence {
  browserFamily: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  browserVersion: string | null;
  evidence: string;
  observedAt: string | null;
  source: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileSourceRecord {
  id: string;
  source: 'config' | 'runtime_observed' | 'persisted_state';
  overrideable: boolean;
  precedence: Array<'config' | 'runtime_observed' | 'persisted_state'>;
  [key: string]: unknown;
}

export interface ServiceProfileTargetReadiness {
  targetServiceId: string;
  loginId: string | null;
  state:
    | 'unknown'
    | 'needs_manual_seeding'
    | 'seeded_unknown_freshness'
    | 'fresh'
    | 'stale'
    | 'blocked_by_attached_devtools'
    | string;
  manualSeedingRequired: boolean;
  evidence: string;
  recommendedAction: string;
  seedingMode?: 'not_required' | 'detached_headed_no_cdp' | 'attachable_ok' | string;
  cdpAttachmentAllowedDuringSeeding?: boolean;
  preferredKeyring?: 'basic_password_store' | 'real_os_keychain' | 'managed_vault' | 'manual_login_profile' | string | null;
  setupScopes?: Array<'signin' | 'chrome_sync' | 'passkeys' | 'browser_plugins' | string>;
  lastVerifiedAt: string | null;
  freshnessExpiresAt: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileAllocation {
  profileId: string;
  profileName: string;
  profileOrigin: 'agent_browser_owned' | 'external_byop' | 'external_observed' | string;
  profileClass: 'default' | 'managed_one_time' | 'durable_named' | 'operator_supplied' | string;
  allocation: string;
  keyring: string;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  targetServiceIds: string[];
  authenticatedServiceIds: string[];
  accountIds: string[];
  targetReadiness: ServiceProfileTargetReadiness[];
  sharedServiceIds: string[];
  holderSessionIds: string[];
  holderCount: number;
  exclusiveHolderSessionIds: string[];
  waitingJobIds: string[];
  waitingJobCount: number;
  conflictSessionIds: string[];
  leaseState: 'available' | 'shared' | 'exclusive' | 'waiting' | 'conflicted' | string;
  recommendedAction: string;
  serviceNames: string[];
  agentNames: string[];
  taskNames: string[];
  browserIds: string[];
  browserSummaries: ServiceProfileAllocationBrowserSummary[];
  tabIds: string[];
  [key: string]: unknown;
}

export interface ServiceProfileAllocationBrowserSummary {
  browserId: string;
  host:
    | 'local_headless'
    | 'local_headed'
    | 'docker_headed'
    | 'remote_headed'
    | 'cloud_provider'
    | 'attached_existing'
    | string;
  health: ServiceBrowserHealthState;
  pid: number | null;
  hasCdpEndpoint: boolean;
  activeSessionIds: string[];
  [key: string]: unknown;
}

export interface ServiceProfileAllocationBrowserHealthSummary {
  profileId: string | null;
  browserCount: number;
  readyBrowserIds: string[];
  nonReadyBrowserIds: string[];
  nonReadyBrowserCount: number;
  healthStates: ServiceBrowserHealthState[];
  hasNonReadyBrowsers: boolean;
  recommendedAction: 'inspect_or_recover_non_ready_profile_browsers' | null;
  compact: string;
  compactLabels: string[];
  browsers: ServiceProfileAllocationBrowserSummary[];
  nonReadyBrowsers: ServiceProfileAllocationBrowserSummary[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanBrowserBuildSelectionSummary {
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  source:
    | 'request'
    | 'site_policy'
    | 'profile_default'
    | 'browser_preference_binding'
    | 'requires_cdp_free'
    | 'service_default'
    | string
    | null;
  evidenceSource:
    | 'operator_request'
    | 'site_policy'
    | 'selected_profile'
    | 'service.browserCapabilityRegistry'
    | 'site_policy_requires_cdp_free'
    | 'service_default'
    | string
    | null;
  summary: string | null;
  operatorOverride: boolean;
  requiresCdpFree: boolean;
  selectedProfileId: string | null;
  selectedProfileBrowserBuild:
    | 'stock_chrome'
    | 'chromiumQ'
    | 'cdp_free_headed'
    | string
    | null;
  selectedPreferenceBindingId: string | null;
  selectedPreferenceBindingReason: string | null;
  profileCompatibilityStatus: string | null;
  profileCompatibilityReason: string | null;
  profileCompatibilityIds: string[];
  validationEvidenceStatus: string | null;
  validationEvidenceReason: string | null;
  validationEvidenceIds: string[];
  auditFlags: string[];
  attentionRequired: boolean;
  compact: string;
  raw: ServiceAccessPlanBrowserBuildSelection | null;
  [key: string]: unknown;
}

export interface ServiceBrowserRecord {
  id: string;
  profileId: string | null;
  health: ServiceBrowserHealthState;
  displayIsolation?: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string | null;
  displayName?: string | null;
  tabHandles?: ServiceTabHandle[];
  recordProvenance?: {
    source: 'caller_projection' | 'persisted_state' | 'runtime_observed' | 'managed_runtime';
    authoritySource: 'caller_projection' | 'legacy_unproven' | 'process_identity' | 'managed_runtime';
    createdAt: string | null;
    lastObservedAt: string | null;
    lifecycleClassification: 'live' | 'reattachable' | 'inert_legacy' | 'review_required';
    recommendedAction: 'close' | 'retire' | 'review' | string;
    recordRevision: number;
    evidenceDigest: string;
  };
  [key: string]: unknown;
}

export interface ServiceProtectedBrowserOwnerObservation {
  schemaVersion: 'agent-browser.protected-browser-owner-observation.v1';
  source: 'protected_lease_authority_receipt';
  operationalAuthority: false;
  launchReceiptId: string;
  ownerId: string;
  ownerGeneration: number;
  logicalBrowserId: string;
  daemonSessionRoute: string;
  processInstanceDigest: string;
  processPid: number;
  ownerRevision: number;
  observedAt: string;
  freshnessExpiresAt: string;
}

export interface ServiceDisplayAllocationRecord {
  id: string;
  displayName: string;
  displayIsolation: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string;
  ownerBrowserId: string | null;
  ownerSessionId: string | null;
  profileId: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  host: 'local_headless' | 'local_headed' | 'docker_headed' | 'remote_headed' | 'cloud_provider' | 'attached_existing' | string;
  state: 'allocating' | 'ready' | 'degraded' | 'released' | 'orphaned' | 'failed' | string;
  routeIds?: string[];
  readiness: Record<string, unknown>;
  createdAt: string | null;
  updatedAt: string | null;
  lastHealthCheckAt: string | null;
  [key: string]: unknown;
}

export interface ServiceRemoteViewRouteRecord {
  id: string;
  provider: string;
  displayAllocationId: string | null;
  browserId: string | null;
  sessionId: string | null;
  routeSource: 'config' | 'pool' | 'discovered' | 'generated' | 'retained_state' | 'fixture' | 'unknown' | string;
  connectionId: string | null;
  connectionName: string | null;
  frameUrl: string | null;
  externalUrl: string | null;
  readOnly: boolean;
  controlInput: 'manual_attached_desktop' | 'cdp' | 'none' | string;
  providerMode: 'simultaneous_view' | 'single_viewer' | 'single_controller' | 'unknown' | 'unavailable' | string;
  state: 'allocating' | 'ready' | 'reconnecting' | 'degraded' | 'released' | 'orphaned' | 'failed' | string;
  viewerLeaseIds?: string[];
  controllerLeaseId?: string | null;
  readiness: Record<string, unknown>;
  lastProviderEvent: string | null;
  [key: string]: unknown;
}

export interface ServiceRoutePoolEntryRecord {
  id: string;
  provider: string;
  routeId: string | null;
  connectionId: string | null;
  connectionName: string | null;
  frameUrl: string | null;
  externalUrl: string | null;
  routeDescriptor?: {
    localEmbedUrl?: string | null;
    publicOperatorUrl?: string | null;
    dashboardEmbedUrl?: string | null;
    healthUrl?: string | null;
    externalUrl?: string | null;
    embeddingPolicy?: string | null;
    providerMode?: string | null;
    [key: string]: unknown;
  } | null;
  target: Record<string, unknown>;
  providerMode: 'simultaneous_view' | 'single_viewer' | 'single_controller' | 'unknown' | 'unavailable' | string;
  state: 'available' | 'allocated' | 'degraded' | 'disabled' | 'unknown' | string;
  readiness: Record<string, unknown>;
  currentRouteAllocationId?: string | null;
  [key: string]: unknown;
}

export interface ServiceViewerLeaseRecord {
  id: string;
  routeId: string | null;
  browserId: string | null;
  viewerId: string | null;
  viewerName: string | null;
  viewerRole: 'observer' | 'controller' | 'pending_controller' | 'none' | string;
  openMode: 'embedded' | 'external' | 'fullscreen' | 'tile' | string;
  state: 'requested' | 'connected' | 'observing' | 'controlling' | 'takeover_requested' | 'reconnecting' | 'disconnected' | 'expired' | 'failed' | string;
  lastViewerEvent: string | null;
  expiresAt: string | null;
  createdAt: string | null;
  updatedAt: string | null;
  lastHeartbeatAt: string | null;
  serviceEventId: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileLeaseRecord {
  schemaVersion: 'agent-browser.profile-lease.v1';
  id: string;
  leaseRevision: string;
  principalId: string | null;
  principalProvenance: 'registered_capability' | 'authenticated_transport' | 'unproven_legacy' | null;
  profileId: string;
  profileIdentityDigest: string | null;
  browserId: string | null;
  sessionIds: string[];
  tabIds: string[];
  mode: 'idle' | 'shared' | 'exclusive' | 'human_takeover' | string;
  state: 'active' | 'owned_idle' | 'stale' | 'foreign_held' | 'identity_reconciliation_required' | string;
  ownerGeneration: number | null;
  processInstanceDigest: string | null;
  routeIds: string[];
  lastHeartbeatAt: string | null;
  expiresAt: string | null;
  cleanupObligation: string | null;
  blockingIdentityAxes: string[];
  authorizedActions: string[];
  recourse: 'acquire_profile' | 'continue_with_active_claim' | 'rejoin_owned_browser' | 'replace_stale_same_principal_session' | 'wait_for_foreign_principal' | 'reconcile_principal_identity';
  observationOnly: boolean;
  [key: string]: unknown;
}

export interface ServiceProfileLeaseFinding {
  code: string;
  severity: string;
  leaseId: string;
  profileId: string;
  message: string;
  safeActions: string[];
}

export interface ServiceProfileLeaseDoctorReport {
  schemaVersion: 'agent-browser.profile-lease.v1';
  observedAt: string;
  healthy: boolean;
  leaseCount: number;
  findings: ServiceProfileLeaseFinding[];
}

export interface ServiceSessionRecord {
  id: string;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  profileId: string | null;
  profileSelectionReason: 'explicit_profile' | 'existing_owner' | 'authenticated_target' | 'account_match' | 'target_match' | 'service_allow_list' | 'browser_build_default' | null;
  profileLeaseDisposition: 'new_browser' | 'reused_browser' | 'active_lease_conflict' | null;
  profileLeaseConflictSessionIds: string[];
  browserCapabilityLaunch: Record<string, unknown> | null;
  lastLeaseObservedAt: string | null;
  [key: string]: unknown;
}

export interface ServiceTabHandleTraceFilter {
  browserId?: string | null;
  profileId?: string | null;
  sessionId?: string | null;
  serviceName?: string | null;
  agentName?: string | null;
  taskName?: string | null;
}

export interface ServiceProfileChildAccess {
  schemaVersion: 'agent-browser.profile-child-access.v1' | string;
  parentPolicyRevision: number;
  accessDecisionId: string;
  subjectId?: string | null;
  identityAssurance: 'unknown' | 'self-declared' | 'authenticated-ingress' | 'registered-capability' | 'operator' | string;
  connectionInstanceId?: string | null;
  connectionState: 'active' | 'disconnected' | string;
  permissions: Array<'profile_use' | 'policy_read' | 'policy_write' | 'tab_create' | 'tab_observe' | 'tab_control_own' | 'tab_close_own' | 'tab_control_any' | 'tab_close_any' | 'view_open' | 'view_control' | 'drain' | 'evict' | 'lifecycle_manage' | 'full_shutdown' | string>;
}

export interface ServiceTabHandle {
  browserId: string;
  sessionName?: string | null;
  tabId: string;
  targetId?: string | null;
  url?: string | null;
  title?: string | null;
  profileId?: string | null;
  profileOrigin: 'agent_browser_owned' | 'external_byop' | 'external_observed' | string;
  leaseId?: string | null;
  leaseState?: 'shared' | 'exclusive' | 'human_takeover' | 'released' | 'expired' | string | null;
  cleanupPolicy?: 'detach' | 'close_tabs' | 'close_browser' | 'release_only' | string | null;
  leaseHeartbeatExpected: boolean;
  ownerSessionId?: string | null;
  profileAccess?: ServiceProfileChildAccess | null;
  jobId?: string | null;
  traceFilter: ServiceTabHandleTraceFilter;
  valid: boolean;
  staleReason?: string | null;
}

export interface ServiceTabRecord {
  id: string;
  browserId: string | null;
  sessionId: string | null;
  lifecycle: string;
  serviceTabHandle?: ServiceTabHandle | null;
  [key: string]: unknown;
}

export interface ServiceMonitorRecord {
  id: string;
  name: string;
  target: Record<string, string>;
  intervalMs: number;
  state: 'active' | 'paused' | 'faulted' | string;
  lastCheckedAt: string | null;
  lastSucceededAt: string | null;
  lastFailedAt: string | null;
  lastResult: string | null;
  consecutiveFailures: number;
  [key: string]: unknown;
}

export interface ServiceMonitorSummary {
  total: number;
  active: number;
  paused: number;
  faulted: number;
  failing: number;
  repeatedFailures: number;
  neverChecked: number;
  failingMonitorIds: string[];
  repeatedFailureMonitorIds: string[];
  neverCheckedMonitorIds: string[];
  lastFailedAt: string | null;
  [key: string]: unknown;
}

export interface ServiceMonitorFilters {
  state: 'active' | 'paused' | 'faulted' | null;
  failedOnly: boolean;
  summary: boolean;
  [key: string]: unknown;
}

export interface ServiceSitePolicyRecord {
  id: string;
  name: string;
  description: string | null;
  aliases: string[];
  originPattern: string | null;
  origins: string[];
  loginIds: string[];
  accountLabels: string[];
  recommendedProfileId: string | null;
  adapterServiceIds: string[];
  tags: string[];
  freshnessContract: string | null;
  troubleshooting: string[];
  [key: string]: unknown;
}

export interface ServiceSitePolicySourceRecord {
  id: string;
  source: 'config' | 'persisted_state' | 'builtin';
  overrideable: boolean;
  precedence: Array<'config' | 'persisted_state' | 'builtin'>;
  [key: string]: unknown;
}

export interface ServiceProviderRecord {
  id: string;
  kind: string;
  displayName: string | null;
  enabled: boolean;
  [key: string]: unknown;
}

export interface ServiceChallengeRecord {
  id: string;
  tabId: string | null;
  kind: string;
  state: string;
  [key: string]: unknown;
}

export interface ServiceEventRecord {
  id: string;
  timestamp: string;
  kind: ServiceEventKind;
  message: string;
  browserId: string | null;
  profileId: string | null;
  sessionId: string | null;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  provenance: ServiceRequestProvenance | null;
  terminalOutcome: ServiceTerminalOutcome | null;
  previousHealth: ServiceBrowserHealthState | null;
  currentHealth: ServiceBrowserHealthState | null;
  details: unknown;
  [key: string]: unknown;
}

export interface ServiceIncidentRecord {
  id: string;
  browserId: string | null;
  monitorId: string | null;
  monitorTarget: Record<string, string> | null;
  monitorResult: string | null;
  label: string;
  state: ServiceIncidentState;
  severity: ServiceIncidentSeverity;
  escalation: ServiceIncidentEscalation;
  recommendedAction: string;
  acknowledgedAt: string | null;
  acknowledgedBy: string | null;
  acknowledgementNote: string | null;
  resolvedAt: string | null;
  resolvedBy: string | null;
  resolutionNote: string | null;
  latestTimestamp: string;
  latestMessage: string;
  latestKind: string;
  currentHealth: ServiceBrowserHealthState | null;
  eventIds: string[];
  jobIds: string[];
  [key: string]: unknown;
}

export interface ServiceListResponse<TRecord> {
  count: number;
  matched?: number;
  total?: number;
  [key: string]: unknown;
}

export interface ServiceJobsResponse extends ServiceListResponse<ServiceJobRecord> {
  jobs: ServiceJobRecord[];
  job?: ServiceJobRecord;
}

export interface ServiceControlPlaneStatus {
  worker_state?: string;
  browser_health?: string;
  queue_depth?: number;
  queue_capacity?: number;
  waiting_profile_lease_job_count?: number;
  service_job_timeout_ms?: number | null;
  service_monitor_interval_ms?: number | null;
  [key: string]: unknown;
}

export interface ServiceRetainedDisplayAllocationSummary {
  count: number;
  applySafeCount: number;
  retainedCount: number;
  classCounts: Record<string, number>;
  applySafeIds: string[];
  retainedIds: string[];
  candidateReasons: Record<string, unknown>;
  explanation?: string;
  cleanupCommand?: string;
  [key: string]: unknown;
}

export interface ServiceBrowserSessionAuthoritySummary {
  modeledBrowserCount: number;
  viableBrowserCount: number;
  attentionBrowserCount: number;
  nonViableBrowserCount: number;
  unknownBrowserCount?: number;
  [key: string]: unknown;
}

export interface ServiceBrowserSessionResourcePressure {
  state: string;
  totalProcessCount: number;
  correlatedProcessCount: number;
  candidateCount: number;
  protectedCount: number;
  observedCount: number;
  observedUnownedAgentBrowserProcessCount: number;
  candidateRssBytes: number;
  totalRssBytes: number;
  reasons: string[];
  [key: string]: unknown;
}

export interface ServiceBrowserSessionAuthorityVerdict {
  key: string;
  browserId: string;
  state: string;
  viable: boolean;
  needsAttention: boolean;
  reasons: string[];
  [key: string]: unknown;
}

export interface ServiceBrowserSessionAuthoritySnapshot {
  schemaVersion: number;
  availability?: 'available' | 'partial' | 'unknown';
  summary: ServiceBrowserSessionAuthoritySummary;
  resourcePressure: ServiceBrowserSessionResourcePressure;
  browserVerdicts: ServiceBrowserSessionAuthorityVerdict[];
  [key: string]: unknown;
}

export interface ServiceStatusObservationError {
  code: 'display_probe_timeout' | 'display_probe_unsupported' | 'display_probe_unavailable' | 'display_probe_failed' | 'runtime_profile_unavailable' | 'process_inventory_unavailable' | 'configured_route_unavailable';
  subject: string;
  message: string;
}

export interface ServiceStatusRoutePresentation {
  frameUrl: string;
  externalUrl: string;
  source: 'route_descriptor' | 'retained_stream' | 'configured_client_url';
}

export interface ServiceStatusViewStreamObservation {
  browserId: string;
  streamId: string;
  state: 'observed' | 'timed_out' | 'unsupported' | 'unavailable' | 'failed';
  observedAt: string | null;
  validUntil: string | null;
  maxAgeMs: number;
  routePresentation: ServiceStatusRoutePresentation | null;
  displayContent: Record<string, unknown> | null;
}

export interface ServiceStatusProjection {
  schemaVersion: 1;
  authority: {
    source: 'reconciled_service_state';
    projectedAt: string;
  };
  observations: {
    state: 'complete' | 'partial' | 'unavailable';
    source: 'local_status_observation_adapter' | 'unavailable_status_observation_adapter' | 'in_memory_status_observation_adapter';
    sourceHostId: string | null;
    observedAt: string | null;
    validUntil: string | null;
    maxAgeMs: number;
    manualBrowsersState: 'observed' | 'partial' | 'unavailable';
    browserProcessState: 'observed' | 'partial' | 'unavailable';
    errors: ServiceStatusObservationError[];
    viewStreams: ServiceStatusViewStreamObservation[];
  };
}

export interface ServiceManualRuntimeBrowser {
  id: string;
  runtimeProfile: string;
  profilePath: string;
  pid: number;
  browserFamily: string | null;
  browserBuild: string | null;
  display: string | null;
  launchMode: string;
  targetUrl: string | null;
  devtoolsPort: number | null;
  automationAvailable: boolean;
  remoteViewRouteId: string | null;
  remoteViewUrl: string | null;
  remoteControlAvailable: boolean;
  nextSafeAction: string;
  startedAt: string | null;
  lastObservedAt: string | null;
  [key: string]: unknown;
}

export interface ServiceRuntimeMultiplicity {
  state?: string;
  steadyState?: boolean;
  counts?: {
    dashboardProcesses?: number;
    runtimeHosts?: number;
    legacyDaemons?: number;
    executableGenerations?: number;
  };
  convergenceWindow?: {
    transactionId?: string;
    state?: string;
    deadline?: string | null;
    active?: boolean;
  } | null;
  issues?: string[];
  [key: string]: unknown;
}

export interface ServiceRuntimeLifecycleAuthority {
  available: boolean;
  registryRevision?: number;
  ownerCount?: number;
  recordCount?: number;
  lifecycleStateCounts?: Record<string, number>;
  cleanupObligationStateCounts?: Record<string, number>;
  state?: string;
  error?: string;
  [key: string]: unknown;
}

export interface ServiceRuntimeLifecycleStatus {
  schemaVersion: 'agent-browser.runtime-lifecycle-status.v1';
  ready: boolean;
  state: string;
  observedAtEpochMs: number | null;
  multiplicity: ServiceRuntimeMultiplicity | null;
  lifecycle: ServiceRuntimeLifecycleAuthority;
  reconciliation: Record<string, unknown> | null;
  resources: Record<string, unknown> | null;
  cleanupObligations: Record<string, unknown> | null;
  retention: {
    profiles: Record<string, unknown> | null;
    generations: Record<string, unknown> | null;
  };
  incident: Record<string, unknown> | null;
  [key: string]: unknown;
}

export interface ServiceProfilePolicyMigrationEntry {
  profileId: string;
  classification: 'shared-local-default' | 'proven-strict-compatibility' | 'ambiguous-legacy';
  targetMode: 'shared-local' | 'restricted' | 'exclusive';
  ambiguity: boolean;
  blocking: boolean;
  reason: string;
}

export interface ServiceProfilePolicyMigrationReport {
  schemaVersion: 'agent-browser.profile-policy-migration.v1';
  migrationId: string;
  sourceRevision: number;
  targetRevision: number;
  entries: ServiceProfilePolicyMigrationEntry[];
  blockingIssueCount: number;
}

export interface ServiceCrashRegenerationStatus {
  schemaVersion: 'agent-browser.crash-regeneration-status.v1';
  transactionId: string;
  state: 'pending' | 'in_progress' | 'interrupted' | 'ready';
  revision: number;
  replayCount: number;
  completedPhases: Array<'runtime_host_authority' | 'browser_authority' | 'display_discovery' | 'guacamole_recovery' | 'route_projection' | 'durable_handoff_resolution' | 'operator_visible_proof'>;
  currentPhase: 'runtime_host_authority' | 'browser_authority' | 'display_discovery' | 'guacamole_recovery' | 'route_projection' | 'durable_handoff_resolution' | 'operator_visible_proof' | null;
  principalId: string;
  profileId: string;
  logicalBrowserId: string;
  sessionRoute: string;
  routeId: string;
  connectionId: string;
  routeUserId: string;
  handoffId: string;
  operatorVisibleReady: boolean;
  recourse: 'inspect_transaction_progress' | 'resume_same_transaction' | 'reuse_durable_handoff';
}

export interface ServiceStateLockActivity {
  lockKind: 'process' | 'file';
  operation: string;
  mode: 'shared' | 'exclusive';
  phase: 'holding' | 'released' | 'timeout' | 'error' | 'poison_recovered';
  waitMs: number;
  holdMs?: number;
}

export interface ServiceStateLockDiagnostics {
  schemaVersion: 'agent-browser.service-state-lock-diagnostics.v1';
  recentCapacity: number;
  active: ServiceStateLockActivity[];
  recent: ServiceStateLockActivity[];
  counters: {
    processAcquisitions: number;
    fileAcquisitions: number;
    processTimeouts: number;
    fileTimeouts: number;
    processPoisonRecoveries: number;
  };
}

/** Retained logical link display data, excluding private recovery/provider authority. */
export interface ServiceManagedHandoff {
  handoffId: string;
  handoffUrl: string;
  sessionId: string;
  tabId: string;
  sessionName: string | null;
  profileId: string | null;
  browserId: string | null;
  createdAtMs: number | null;
  expiresAtMs: number | null;
  expired?: boolean | null;
  retentionTime?: { origin: { schemaVersion: string; epoch: string; earliestUtcMs: number; latestUtcMs: number }; lifetimeMs: number } | null;
  linkState: 'active' | 'expired' | 'time_unqualified';
  targetState: 'reported' | 'expired' | 'ended';
  taskMetadata: Record<string, unknown> | null;
  tabLifetime: Record<string, unknown> | null;
  pendingHuman: { handoffId: string; requestedAtMs: number; expiresAtMs: number | null } | null;
}

/** Owner-published inventory; reported is not native viewer readiness. */
/** Fresh read-only presence; absence of this field means unverified. */
export interface ServiceManagedPresence {
  state: 'live' | 'absent' | 'unknown';
  source?: 'remote-view-and-cdp' | 'cdp';
}

/** Current original-process posture, independent of viewer or account readiness. */
export interface ServiceBrowserModeInspection {
  schemaVersion: 'agent-browser.browser-mode.v1';
  browserId: string; profileId: string; pid: number;
  mode: 'cdp' | 'cdp_free' | 'unverified';
  observedAtMs: number;
  ownership: 'managed' | 'app_provided';
  reason: string | null;
  executable: { name: string | null; family: string | null; version: string | null };
  capabilities: { debugging: 'enabled' | 'disabled' | 'unverified'; nativeObservation: 'unverified'; nativeInput: 'unverified' };
}

export interface ServiceManagedWorkspace {
  schemaVersion: 'agent-browser.managed-workspace.v1';
  source: 'managed-owner';
  /** Authoritative display metadata; profile directories stay private. */
  profiles?: Record<string, { id: string; name: string; kind: 'named' | 'disposable' }>;
  /** Time of bounded live observations; absent or stale means unverified. */
  observedAtMs?: number;
  observationAgeMs?: number;
  /** Absent on older owners; empty means no retained links. */
  handoffs?: Record<string, ServiceManagedHandoff>;
  /** Live page targets in owned browsers without a managed task record. */
  observedTabs?: Record<string, { id: string; browserId: string; targetId: string; title: string | null; url: string | null }>;
  browsers: Record<string, {
    id: string; profileId: string; pid: number;
    desktop: { desktop_id: string; generation: number; friendly_route_label: string } | null;
    activeSessionIds: string[]; state: 'reported' | 'sleeping';
    presence?: ServiceManagedPresence;
    browserMode?: ServiceBrowserModeInspection;
  }>;
  sessions: Record<string, {
    id: string; name: string; profileId: string; browserId: string;
    createdAtMs: number; lastActivityAtMs: number; expiresAtMs: number; currentTabId: string | null;
  }>;
  tabs: Record<string, {
    id: string; targetId: string; browserId: string; sessionId: string;
    presence?: ServiceManagedPresence;
    createdAtMs: number; url: string | null;
    /** Live exact-target observation; absent on older owners or unavailable targets. */
    title?: string | null;
    taskMetadata: Record<string, unknown> | null;
    lifetime: Record<string, unknown> | null;
    pendingHuman: Record<string, unknown> | null;
  }>;
}

export interface ServiceBrowserRuntimeOperationalStatus {
  schemaVersion: 'agent-browser.runtime-operational-status.v1';
  workspace?: ServiceManagedWorkspace;
  state: 'available' | 'unavailable';
  failureCode?: string;
  launchAdmission: {
    schemaVersion: 'agent-browser.browser-launch-admission.v1';
    state: 'admitted' | 'rejected';
    availableMemoryBytes: number | null;
    minimumAvailableMemoryBytes: number;
    availableDiskBytes: number | null;
    minimumAvailableDiskBytes: number;
    hostProcessCount: number | null;
    hostProcessLimit: number | null;
    browserProcessCount: number | null;
    maximumBrowserProcesses: number;
    memoryReserveSource?: string;
    reasons: string[];
  };
  storage?: {
    integrityState: 'ok';
    databaseBytes: number;
    backupState: 'missing' | 'verified' | 'gap';
    backupSha256: string | null;
    terminalHistory?: { activeLimit: number; archivedSessionCount: number; archivedTabCount: number; retention: 'durable_no_expiry' | 'diagnostic_retention_policy' };
  };
  migration?: {
    importedSourceCount: number;
    archiveState: 'present' | 'missing' | 'invalid' | 'unavailable';
  };
}

export interface ServiceStatusResponse {
  browserRuntime?: ServiceBrowserRuntimeOperationalStatus;
  control_plane?: ServiceControlPlaneStatus;
  service_state: Record<string, unknown> & {
    profilePolicyMigration?: ServiceProfilePolicyMigrationReport | null;
  };
  challengeTaskSummary?: {
    totalCount: number;
    activeCount: number;
    terminalCount: number;
    cooldownCount: number;
    interventionCount: number;
    pendingEffectCount: number;
  };
  profileAllocations: ServiceProfileAllocation[];
  manualBrowsers?: ServiceManualRuntimeBrowser[];
  retainedDisplayAllocations?: ServiceRetainedDisplayAllocationSummary;
  presentationCapacity?: ServicePresentationCapacityProjection;
  desktopEvidencePolicy?: ServiceDesktopEvidencePolicyProjection;
  browserSessionAuthority?: ServiceBrowserSessionAuthoritySnapshot;
  statusProjection?: ServiceStatusProjection;
  serviceStateLockDiagnostics?: ServiceStateLockDiagnostics;
  runtimeLifecycle?: ServiceRuntimeLifecycleStatus;
  crashRegenerationTransactions?: ServiceCrashRegenerationStatus[];
  launchConfig?: {
    defaultBrowserBuild: string | null;
    stealthCdpChromiumRequired: boolean;
    stealthCdpChromiumReady: boolean;
    executablePath: string | null;
    executablePathSource?: string | null;
    executablePathExists: boolean | null;
    browserBuildManifests?: Record<string, {
      manifestPath?: string | null;
      manifestExists?: boolean;
      manifestValid?: boolean;
      ready?: boolean;
      artifactDir?: string | null;
      artifactName?: string | null;
      schema?: string | null;
      chromeVersion?: string | null;
      chromiumSha?: string | null;
      patchsetSha?: string | null;
      executablePath?: string | null;
      executablePathExists?: boolean;
      executableSha256?: string | null;
      smokePath?: string | null;
      smokeSuccess?: boolean | null;
      navigatorWebdriver?: string | null;
      warnings?: Array<{ code?: string; severity?: string; message?: string; [key: string]: unknown }>;
      [key: string]: unknown;
    }>;
    profileSmoke: {
      available: boolean;
      command: string;
      reason: string;
      isWsl: boolean;
      executableOnWindowsMount: boolean;
      description: string;
      [key: string]: unknown;
    };
    warnings: Array<{ code: string; severity: string; message: string; [key: string]: unknown }>;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface ServicePresentationCapacityProjection {
  totalSlots: number;
  slotIds: string[];
  configuredHardMaximum: number;
  pressureAdmittedMaximum: number;
  slotCounts: Record<string, number>;
  humanProtectedCapacity: number;
  recoveryReservedCapacity: number;
  queuedByPriority: Record<string, number>;
  oldestWaitTicks?: number | null;
  bindingWarnings: string[];
}

export interface ServiceDesktopEvidencePolicyProjection {
  schemaVersion: 'agent-browser.desktop-evidence-policy.v1';
  pageEvidenceTransport: 'cdp';
  desktopEvidenceSurfaces: string[];
  humanContinuationSurfaces: string[];
  captureReadyProofRequired: true;
  pairedPageAbsenceRequired: true;
  genericCdpFailureAuthorizesDesktop: false;
  configuredProductionInput: 'controlled_x11_exact_generation_required';
}

export interface ServiceStatusMcpToolCallOptions {
  fullTabHistory?: boolean;
}

export interface ServiceStatusMcpToolCall {
  name: 'service_status';
  arguments: ServiceStatusMcpToolCallOptions;
}

export interface ServiceContractEndpoint {
  method?: string;
  route?: string;
  tool?: string;
  argumentsSchemaId?: string;
  toolCallSchemaId?: string;
  [key: string]: unknown;
}

export interface ServiceContractRecord {
  version: string;
  schemaId: string;
  schemaPath?: string;
  http?: ServiceContractEndpoint;
  mcp?: ServiceContractEndpoint;
  actions?: string[];
  actionCount?: number;
  tool?: string;
  [key: string]: unknown;
}

export interface ServiceContractsResponse {
  schemaVersion: string;
  contracts: Record<string, ServiceContractRecord>;
  http: Record<string, unknown>;
  mcp: Record<string, unknown>;
  [key: string]: unknown;
}

export interface ServiceBrowserCapabilityRegistryResponse {
  browserHosts: Array<Record<string, unknown>>;
  browserExecutables: Array<Record<string, unknown>>;
  browserCapabilities: Array<Record<string, unknown>>;
  profileCompatibility: Array<Record<string, unknown>>;
  browserPreferenceBindings: Array<Record<string, unknown>>;
  validationEvidence: Array<Record<string, unknown>>;
  generatedAt?: string | null;
  [key: string]: unknown;
}

export interface ServiceProfilesResponse extends ServiceListResponse<ServiceProfileRecord> {
  profiles: ServiceProfileRecord[];
  profileSources: ServiceProfileSourceRecord[];
  profileAllocations: ServiceProfileAllocation[];
}

export interface ServiceProfileAllocationResponse {
  profileAllocation: ServiceProfileAllocation;
  [key: string]: unknown;
}

export interface ServiceProfileReadinessResponse {
  profileId: string;
  targetReadiness: ServiceProfileTargetReadiness[];
  count: number;
  [key: string]: unknown;
}

export type ServiceProfileDiagnosisState = 'ready' | 'repairable' | 'manual_action' | 'blocked' | 'reset_available';

export interface ServiceProfileDiagnosisFinding {
  code: string;
  axis: string;
  severity: string;
  blocking: boolean;
  message: string;
  evidence: string[];
  recourse: string;
}

export interface ServiceProfileDiagnosisResponse {
  schemaVersion: 'agent-browser.profile-diagnosis.v1' | string;
  diagnosisId: string;
  observedAt: string;
  state: ServiceProfileDiagnosisState;
  profile: Record<string, unknown>;
  runtime: Record<string, unknown>;
  ownership: Record<string, unknown>;
  chromeLocks: Record<string, unknown>;
  readiness: Record<string, unknown>;
  presentation: Record<string, unknown>;
  decision: Record<string, unknown>;
  trace: Record<string, unknown>;
  findings: ServiceProfileDiagnosisFinding[];
  [key: string]: unknown;
}

export interface ServiceProfileSeedingHandoffResponse {
  profileId: string;
  profileName: string;
  targetServiceId: string;
  loginId: string | null;
  manualSeedingRequired: boolean;
  seedingMode: 'not_required' | 'detached_headed_no_cdp' | 'attachable_ok' | string;
  cdpAttachmentAllowedDuringSeeding: boolean;
  preferredKeyring: 'basic_password_store' | 'real_os_keychain' | 'managed_vault' | 'manual_login_profile' | string | null;
  setupScopes: Array<'signin' | 'chrome_sync' | 'passkeys' | 'browser_plugins' | string>;
  recommendedAction: string;
  url: string;
  command: string;
  lifecycle: ServiceProfileSeedingHandoffLifecycle;
  operatorSteps: string[];
  operatorIntervention: ServiceProfileSeedingOperatorIntervention;
  warnings: string[];
  [key: string]: unknown;
}

export type ServiceProfileSeedingHandoffState =
  | 'not_required'
  | 'needs_manual_seeding'
  | 'seeding_launched_detached'
  | 'seeding_waiting_for_close'
  | 'completion_declared_waiting_for_close'
  | 'seeding_closed_unverified'
  | 'verification_pending'
  | 'fresh'
  | 'failed'
  | 'abandoned'
  | string;

export interface ServiceProfileSeedingHandoffLifecycle {
  id: string;
  profileId: string;
  targetServiceId: string;
  state: ServiceProfileSeedingHandoffState;
  pid: number | null;
  startedAt: string | null;
  expiresAt: string | null;
  lastPromptedAt: string | null;
  declaredCompleteAt: string | null;
  closedAt: string | null;
  updatedAt: string | null;
  actor: string | null;
  note: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileSeedingOperatorIntervention {
  state: ServiceProfileSeedingHandoffState;
  severity: 'info' | 'attention' | 'action_required' | 'danger' | string;
  title: string;
  message: string;
  ownedBy: 'agent-browser' | string;
  defaultChannels: Array<'api' | 'mcp' | 'dashboard' | 'desktop' | 'webhook' | 'agent' | string>;
  optionalChannels: Array<'api' | 'mcp' | 'dashboard' | 'desktop' | 'webhook' | 'agent' | string>;
  desktopPopupPolicy: 'disabled' | 'optional_policy_controlled' | 'required' | string;
  blocksProfileLease: boolean;
  completionSignals: Array<
    'seeding_browser_closed' | 'operator_or_agent_declared_complete' | 'post_seeding_probe_records_freshness' | string
  >;
  actions: ServiceProfileSeedingOperatorAction[];
  [key: string]: unknown;
}

export interface ServiceProfileSeedingOperatorAction {
  id: string;
  label: string;
  kind: 'operator_command' | 'operator_instruction' | 'service_request' | 'operator_remedy' | string;
  safety: 'safe' | 'caution' | 'danger' | string;
  description: string;
  command?: string;
  [key: string]: unknown;
}

export interface ServiceProfileSeedingHandoffOptions extends ServiceIdOptions {
  targetServiceId?: string;
}

export interface ServiceProfileSeedingHandoffUpdateOptions extends ServiceProfileSeedingHandoffOptions {
  state?: ServiceProfileSeedingHandoffState;
  pid?: number;
  startedAt?: string;
  expiresAt?: string;
  lastPromptedAt?: string;
  declaredCompleteAt?: string;
  closedAt?: string;
  actor?: string;
  note?: string;
}

export interface ServiceProfileSeedingHandoffUpdateResponse {
  id: string;
  profileId: string;
  targetServiceId: string;
  handoff: ServiceProfileSeedingHandoffLifecycle;
  seedingHandoff: ServiceProfileSeedingHandoffResponse;
  updated: boolean;
  [key: string]: unknown;
}

export interface ServiceBrowsersResponse extends ServiceListResponse<ServiceBrowserRecord> {
  browsers: ServiceBrowserRecord[];
  protectedBrowserOwnerObservations: Record<string, ServiceProtectedBrowserOwnerObservation>;
}

export interface ServiceDisplayAllocationsResponse extends ServiceListResponse<ServiceDisplayAllocationRecord> {
  displayAllocations: ServiceDisplayAllocationRecord[];
}

export interface ServiceRemoteViewRoutesResponse extends ServiceListResponse<ServiceRemoteViewRouteRecord> {
  remoteViewRoutes: ServiceRemoteViewRouteRecord[];
}

export interface ServiceRemoteViewRoutePreflightResponse {
  status: 'preflight_ready' | string;
  preflightStatus: 'ready' | 'partial' | 'stale' | 'blocked' | string;
  observedAt: string;
  routeId?: string | null;
  displayAllocationId?: string | null;
  routePoolEntryId?: string | null;
  browserId: string;
  sessionName: string;
  routeBinding: Record<string, unknown>;
  acquisitionPlan: Record<string, unknown>;
  fastPreflight: {
    status: 'ready' | 'partial' | 'stale' | 'blocked' | string;
    observedAt?: string | null;
    noLaunch: true;
    source?: string;
    nextAction?: string;
    components: Record<string, unknown>[];
    blockers?: Record<string, unknown>[];
    stale?: Record<string, unknown>[];
    notChecked?: Record<string, unknown>[];
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface ServiceRoutePoolResponse extends ServiceListResponse<ServiceRoutePoolEntryRecord> {
  routePool: ServiceRoutePoolEntryRecord[];
}

export interface ServiceViewerLeasesResponse extends ServiceListResponse<ServiceViewerLeaseRecord> {
  viewerLeases: ServiceViewerLeaseRecord[];
}

export interface ServiceProfileLeasesResponse extends ServiceListResponse<ServiceProfileLeaseRecord> {
  profileLeases: ServiceProfileLeaseRecord[];
  observedAt: string;
  doctor: ServiceProfileLeaseDoctorReport;
}

export interface ServiceProfileLeaseDetailResponse {
  lease: ServiceProfileLeaseRecord;
  observedAt: string;
}

export interface ServiceProfileLeaseExplainResponse extends ServiceProfileLeaseDetailResponse {
  explanation: {
    recourse: ServiceProfileLeaseRecord['recourse'];
    blockingIdentityAxes: string[];
    authorizedActions: string[];
    observationOnly: boolean;
    findings: ServiceProfileLeaseFinding[];
  };
}

export interface ServiceProfileLeaseDoctorResponse {
  doctor: ServiceProfileLeaseDoctorReport;
}

export interface ServiceLeaseTerminalReceipt {
  schemaVersion: 'agent-browser.lease-terminal-receipt.v1';
  receiptId: string;
  requestDigest: string;
  idempotencyKey: string;
  operation: 'release';
  resource: { kind: string; id: string };
  claimId: string;
  principalId: string;
  capabilityId: string;
  capabilityRevision: number;
  claimRevision: number;
  releasedFencingToken: number;
  terminalFencingToken: number;
  authorityRevision: number;
  terminalResult: 'released';
  occurredAt: string;
}

export interface ServiceProfileLeaseMutationResponse {
  operation: 'rejoin' | 'renew' | 'release';
  lease: ServiceProfileLeaseRecord;
  previousLeaseRevision: string;
  leaseRevision: string;
  principalId: string;
  profileId: string;
  appliedAt: string;
  canonicalTerminalReceipt?: ServiceLeaseTerminalReceipt;
  replayed?: boolean;
}

export interface ServiceProfileLeaseReconcilePlan {
  schemaVersion: 'agent-browser.profile-lease-reconcile-plan.v1';
  planId: string;
  leaseId: string;
  leaseRevision: string;
  principalId: string;
  profileId: string;
  bootEpoch: string | null;
  effectCapable: boolean;
  blockedReasons: string[];
  idempotencyKey: string;
  expiresAt: string;
  seal: string;
  [key: string]: unknown;
}

export interface ServiceProfileLeaseReconcileReceipt {
  schemaVersion: 'agent-browser.profile-lease-reconcile-receipt.v1';
  idempotencyKey: string;
  planId: string;
  leaseId: string;
  principalId: string;
  replayed: boolean;
  transitionCount: number;
  resultingLeaseRevision: string;
  [key: string]: unknown;
}

export interface ServiceProfileLeaseReconcilePlanResponse { plan: ServiceProfileLeaseReconcilePlan; }
export interface ServiceProfileLeaseReconcileApplyResponse { receipt: ServiceProfileLeaseReconcileReceipt; }

export interface ServiceLeaseRecoveryAuthorization {
  schemaVersion: 'agent-browser.lease-recovery-authorization.v4';
  signingKeyId: string;
  signingKeyEpoch: number;
  resource: ServiceLeaseResourceKey;
  claimId: string;
  principalId: string;
  recoveryControllerId: string;
  recoveryControllerRevision: number;
  claimRevision: number;
  fencingToken: number;
  idempotencyKey: string;
  issuedAt: string;
  authorizationExpiresAt: string;
  claimExpiresAt: string;
  transitionDeadline: string;
  ownerGeneration: number | null;
  proof: string;
}

export interface ServiceLeaseRecoveryReceipt {
  schemaVersion: 'agent-browser.lease-recovery-receipt.v1';
  receiptId: string;
  requestDigest: string;
  idempotencyKey: string;
  operation: 'recover';
  resource: ServiceLeaseResourceKey;
  claimId: string;
  principalId: string;
  recoveryControllerId: string;
  recoveryControllerRevision: number;
  previousClaimRevision: number;
  claimRevision: number;
  previousFencingToken: number;
  fencingToken: number;
  authorityRevision: number;
  expiresAt: string;
  transitionDeadline: string;
  ownerGeneration: number | null;
  terminalResult: 'recovered';
  occurredAt: string;
}

export interface ServiceProfileLeaseRecoveryPlanResponse {
  schemaVersion: 'agent-browser.lease-recovery-plan-response.v1';
  planId: string;
  leaseId: string;
  leaseRevision: string;
  effectState: 'no_effect';
  plan: ServiceLeaseRecoveryAuthorization;
  createdAt: string;
  expiresAt: string;
}

export interface ServiceProfileLeaseRecoveryApplyResponse {
  schemaVersion: 'agent-browser.lease-recovery-apply-response.v1';
  claimId: string;
  claim: ServiceActiveLeaseClaim | null;
  receipt: ServiceLeaseRecoveryReceipt;
  replayed: boolean;
}

export interface ServiceProducerBuildIdentity extends Record<string, unknown> {
  packageVersion: string;
  sourceRevision: string | null;
  sourceTreeState: string;
  binarySha256: string | null;
  supportGenerationId: string | null;
  supportManifestSha256: string | null;
  unavailableReasons: string[];
}
export interface ServiceProfileRecoveryPlan extends Record<string, unknown> {
  schemaVersion: 'agent-browser.profile-recovery-plan.v1';
  planId: string;
  recoveryId: string;
  producerBuildIdentity: ServiceProducerBuildIdentity;
  integritySeal: string;
  identities: { principalId: string; profileId: string; daemonSessionRoute: string; [key: string]: unknown };
}
export interface ServiceProfileRecoveryReceipt extends Record<string, unknown> {
  schemaVersion: 'agent-browser.profile-recovery-receipt.v1';
  recoveryId: string;
  planId: string;
  principalId: string;
  profileId: string;
  producerBuildIdentity?: ServiceProducerBuildIdentity;
  terminalResult: string;
}
export interface ServiceProfileLifecycleTrace {
  requestId: string | null;
  jobId: string | null;
  profileId: string;
  eventFilter: { profileId: string };
  incidentFilter: { profileId: string };
}
export interface ServiceProfileRecoveryPlanResponse { outcome: { recovery?: ServiceProfileRecoveryPlan; [key: string]: unknown }; trace: ServiceProfileLifecycleTrace; }
export interface ServiceLeaseResourceKey {
  kind: 'profile' | 'runtime_lane' | 'service_session' | 'tab' | 'viewer' | 'controller' | 'presentation_route' | 'installer_transaction';
  id: string;
}
export interface ServiceActiveLeaseClaim {
  schemaVersion: 'agent-browser.lease-authority.v1';
  claimId: string;
  resource: ServiceLeaseResourceKey;
  parentClaimId: string | null;
  principalId: string;
  capabilityId: string;
  capabilityRevision: number;
  mode: 'ephemeral' | 'strict';
  revision: number;
  fencingToken: number;
  idempotencyKey: string;
  acquiredAt: string;
  heartbeatAt: string;
  expiresAt: string;
  transitionDeadline: string | null;
  recoveryControllerId: string | null;
  bootEpoch: string | null;
  ownerGeneration: number | null;
}
export interface ServiceLeaseEffectAuthorization {
  schemaVersion: 'agent-browser.lease-effect-authorization.v5';
  signingKeyId: string;
  signingKeyEpoch: number;
  resource: ServiceLeaseResourceKey;
  claimId: string;
  principalId: string;
  capabilityId: string;
  capabilityRevision: number;
  claimRevision: number;
  fencingToken: number;
  ownerGeneration: number | null;
  actionClass: string;
  audience: string;
  operationIdempotencyKey: string;
  issuedAt: string;
  authorizationExpiresAt: string;
  proof: string;
}
export interface ServiceLeaseAcquisitionReceipt {
  schemaVersion: 'agent-browser.lease-acquisition-receipt.v1';
  receiptId: string;
  requestDigest: string;
  idempotencyKey: string;
  resource: ServiceLeaseResourceKey;
  principalId: string;
  capabilityId: string;
  capabilityRevision: number;
  claimId: string;
  claimRevision: number;
  fencingToken: number;
  authorityRevision: number;
  occurredAt: string;
}
export interface ServiceProtectedProfileClaim {
  resource: ServiceLeaseResourceKey;
  claimId: string;
  principalId: string;
  capabilityId: string;
  capabilityRevision: number;
  claimRevision: number;
  fencingToken: number;
  expiresAt: string;
}
export interface ServiceProtectedBrowserOwner {
  launchReceiptId: string;
  ownerId: string;
  ownerGeneration: number;
  logicalBrowserId: string;
  daemonSessionRoute: string;
  processInstanceDigest: string;
  processPid: number;
  revision: number;
}
export interface ServiceProtectedLeaseAuthorityResult {
  kind: 'protected';
  claim: ServiceProtectedProfileClaim;
  owner: ServiceProtectedBrowserOwner;
  replayed: boolean;
}
export interface ServiceProfileAcquireResponse {
  outcome: { state: 'acquired' | 'recovery_available' | 'blocked'; automatic: boolean; recovery?: ServiceProfileRecoveryPlan; [key: string]: unknown };
  leaseAuthority?: ServiceProtectedLeaseAuthorityResult;
  leaseClaim?: ServiceActiveLeaseClaim;
  leaseEffectAuthorization?: ServiceLeaseEffectAuthorization;
  leaseAcquisitionReceipt?: ServiceLeaseAcquisitionReceipt;
  leaseAcquisitionReplayed?: boolean;
}
export interface ServiceProfileRecoveryApplyResponse { outcome: Record<string, unknown>; receipt: ServiceProfileRecoveryReceipt; replayed: boolean; trace: ServiceProfileLifecycleTrace; }
export interface ServiceProfileRecoveryStatusResponse { recoveryId: string; state: string; receipt: ServiceProfileRecoveryReceipt | null; }

export interface ServiceSessionsResponse extends ServiceListResponse<ServiceSessionRecord> {
  sessions: ServiceSessionRecord[];
}

export interface ServiceTabsResponse extends ServiceListResponse<ServiceTabRecord> {
  tabs: ServiceTabRecord[];
}

export interface ServiceMonitorsResponse extends ServiceListResponse<ServiceMonitorRecord> {
  monitors: ServiceMonitorRecord[];
  filters?: ServiceMonitorFilters;
  summary?: ServiceMonitorSummary;
}

export interface ServiceSitePoliciesResponse extends ServiceListResponse<ServiceSitePolicyRecord> {
  sitePolicies: ServiceSitePolicyRecord[];
  sitePolicySources: ServiceSitePolicySourceRecord[];
}

export interface ServiceProvidersResponse extends ServiceListResponse<ServiceProviderRecord> {
  providers: ServiceProviderRecord[];
}

export interface ServiceChallengesResponse extends ServiceListResponse<ServiceChallengeRecord> {
  challenges: ServiceChallengeRecord[];
}

export interface ServiceReconcileResponse {
  reconciled: boolean;
  browserCount: number;
  changedBrowsers: number;
  expiredSessionLeases: string[];
  expiredSessionLeaseCount: number;
  remoteViewRepair: {
    unavailableRoutePoolEntries: number;
    restoredRoutePoolEntries: number;
    releasedRoutePoolEntries: number;
    orphanedDisplayAllocations: number;
    orphanedRoutes: number;
    releasedViewerLeases: number;
    expiredViewerLeases: number;
    clearedControllerLeases: number;
    repaired: number;
    released: number;
    skippedUnsafe: number;
    [key: string]: unknown;
  };
  routePoolRefresh: {
    requested: boolean;
    authoritativeEntryCount: number;
    insertedEntryIds: string[];
    updatedEntryIds: string[];
    unchangedEntryIds: string[];
    skippedActiveConflictEntryIds: string[];
    [key: string]: unknown;
  };
  service_state: Record<string, unknown>;
  [key: string]: unknown;
}

export interface ServiceProfileUpsertResponse {
  id: string;
  upserted: boolean;
  profile: ServiceProfileRecord;
  [key: string]: unknown;
}

export interface ServiceProfileDeleteResponse {
  id: string;
  deleted: boolean;
  profile: ServiceProfileRecord | null;
  [key: string]: unknown;
}

export interface ServiceSessionUpsertResponse {
  id: string;
  upserted: boolean;
  session: ServiceSessionRecord;
  [key: string]: unknown;
}

export interface ServiceSessionDeleteResponse {
  id: string;
  deleted: boolean;
  session: ServiceSessionRecord | null;
  [key: string]: unknown;
}

export interface ServiceSitePolicyUpsertResponse {
  id: string;
  upserted: boolean;
  sitePolicy: ServiceSitePolicyRecord;
  [key: string]: unknown;
}

export interface ServiceSitePolicyDeleteResponse {
  id: string;
  deleted: boolean;
  sitePolicy: ServiceSitePolicyRecord | null;
  [key: string]: unknown;
}

export interface ServiceProviderUpsertResponse {
  id: string;
  upserted: boolean;
  provider: ServiceProviderRecord;
  [key: string]: unknown;
}

export interface ServiceProviderDeleteResponse {
  id: string;
  deleted: boolean;
  provider: ServiceProviderRecord | null;
  [key: string]: unknown;
}

export type ServiceBrowserCapabilityRegistryCollection =
  | 'browserHosts'
  | 'browserExecutables'
  | 'browserCapabilities'
  | 'profileCompatibility'
  | 'browserPreferenceBindings'
  | 'validationEvidence';

export interface ServiceBrowserCapabilityRegistryUpsertResponse {
  id: string;
  collection: ServiceBrowserCapabilityRegistryCollection;
  upserted: true;
  advisory: true;
  routingApplied: false;
  record: Record<string, unknown>;
  browserCapabilityRegistry: ServiceBrowserCapabilityRegistryResponse;
  counts: {
    browserHosts: number;
    browserExecutables: number;
    browserCapabilities: number;
    profileCompatibility: number;
    browserPreferenceBindings: number;
    validationEvidence: number;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface ServiceMonitorUpsertResponse {
  id: string;
  upserted: boolean;
  monitor: ServiceMonitorRecord;
  [key: string]: unknown;
}

export interface ServiceMonitorDeleteResponse {
  id: string;
  deleted: boolean;
  monitor: ServiceMonitorRecord | null;
  [key: string]: unknown;
}

export interface ServiceMonitorRunDueResult {
  monitorId: string;
  checkedAt: string;
  success: boolean;
  result: string;
  target: Record<string, string>;
  staleProfileIds: string[];
  [key: string]: unknown;
}

export interface ServiceMonitorRunDueResponse {
  checked: number;
  succeeded: number;
  failed: number;
  monitorIds: string[];
  results: ServiceMonitorRunDueResult[];
  accessPlanSummary?: ServiceAccessPlanMonitorRunDueSummary;
  [key: string]: unknown;
}

export interface ServiceMonitorStateResponse {
  id: string;
  monitor: ServiceMonitorRecord;
  state: 'active' | 'paused' | 'faulted' | string;
  updated: boolean;
  [key: string]: unknown;
}

export interface ServiceMonitorTriageResponse extends ServiceMonitorStateResponse {
  resetFailures: boolean;
  acknowledged: boolean;
  incident: ServiceIncidentRecord | null;
}

export interface ServiceRemediesApplyResponse {
  applied: boolean;
  escalation: 'browser_degraded' | 'monitor_attention' | 'os_degraded_possible';
  count: number;
  monitorIds: string[];
  monitorResults: ServiceMonitorTriageResponse[];
  browserIds: string[];
  browserResults: Array<ServiceBrowserRetryResponse & { id: string }>;
  [key: string]: unknown;
}

export interface ServiceJobCancelResponse {
  cancelled: boolean;
  job: ServiceJobRecord;
  [key: string]: unknown;
}

export interface ServiceBrowserRetryResponse {
  retryEnabled: boolean;
  browser: ServiceBrowserRecord;
  incident: ServiceIncidentRecord | null;
  [key: string]: unknown;
}

export interface ServiceIncidentAcknowledgeResponse {
  acknowledged: boolean;
  incident: ServiceIncidentRecord;
  [key: string]: unknown;
}

export interface ServiceIncidentResolveResponse {
  resolved: boolean;
  incident: ServiceIncidentRecord;
  [key: string]: unknown;
}

export interface ServiceEventsResponse extends ServiceListResponse<ServiceEventRecord> {
  events: ServiceEventRecord[];
}

export interface ServiceIncidentSummaryGroup {
  escalation: string;
  severity: string;
  state: string;
  count: number;
  latestTimestamp: string;
  recommendedAction: string;
  incidentIds: string[];
  browserIds: string[];
  monitorIds: string[];
  remedyApplyCommand: string | null;
  [key: string]: unknown;
}

export interface ServiceIncidentSummary {
  groupCount: number;
  groups: ServiceIncidentSummaryGroup[];
  [key: string]: unknown;
}

export interface ServiceIncidentsResponse extends ServiceListResponse<ServiceIncidentRecord> {
  incidents: ServiceIncidentRecord[];
  incident?: ServiceIncidentRecord;
  events?: ServiceEventRecord[];
  jobs?: ServiceJobRecord[];
  summary?: ServiceIncidentSummary;
  filters?: Record<string, unknown>;
}

export interface ServiceIncidentActivityResponse {
  incident: ServiceIncidentRecord;
  activity: Record<string, unknown>[];
  count: number;
  [key: string]: unknown;
}

export interface ServiceTraceProfileLeaseWait {
  jobId: string;
  profileId: string | null;
  outcome: string;
  startedAt: string | null;
  endedAt: string | null;
  waitedMs: number | null;
  retryAfterMs: number | null;
  conflictSessionIds: string[];
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  [key: string]: unknown;
}

export interface ServiceTraceProfileLeaseWaitSummary {
  count: number;
  activeCount: number;
  completedCount: number;
  waits: ServiceTraceProfileLeaseWait[];
  [key: string]: unknown;
}

export interface ServiceTraceBrowserCapabilityLaunch {
  source: 'event' | 'session' | string;
  timestamp: string | null;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  browserId: string | null;
  profileId: string | null;
  sessionId: string | null;
  applied: boolean;
  reason: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  bindingId: string | null;
  hostId: string | null;
  executableId: string | null;
  capabilityId: string | null;
  executablePath: string | null;
  profileCompatibilityIds: string[];
  validationEvidenceIds: string[];
  [key: string]: unknown;
}

export interface ServiceTraceBrowserCapabilityLaunchSummary {
  count: number;
  appliedCount: number;
  skippedCount: number;
  launches: ServiceTraceBrowserCapabilityLaunch[];
  [key: string]: unknown;
}

export interface ServiceTraceDisplayAllocation {
  displayIsolation: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string;
  label: string;
  count: number;
  jobIds: string[];
  [key: string]: unknown;
}

export interface ServiceTraceDisplayAllocationSummary {
  count: number;
  recordedCount: number;
  unrecordedCount: number;
  privateVirtualDisplayCount: number;
  sharedDisplayCount: number;
  ambientDisplayCount: number;
  allocations: ServiceTraceDisplayAllocation[];
  unrecordedJobIds: string[];
  [key: string]: unknown;
}

export interface ServiceTraceContextAttention {
  required: boolean;
  owner: 'none' | 'operator' | 'service' | string;
  severity: 'info' | 'warning' | string;
  reason: 'none' | 'incidents_present' | 'missing_caller_label' | string;
  message: string;
  suggestedActions: Array<
    | 'inspect_incidents'
    | 'review_trace_activity'
    | 'apply_remedy_if_available'
    | 'include_service_name'
    | 'include_agent_name'
    | 'include_task_name'
    | string
  >;
  presentation: 'client_decides' | string;
  [key: string]: unknown;
}

export interface ServiceTraceSummaryContext {
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  browserId: string | null;
  profileId: string | null;
  sessionId: string | null;
  namingWarnings: ServiceNamingWarning[];
  hasNamingWarning: boolean;
  eventCount: number;
  jobCount: number;
  incidentCount: number;
  activityCount: number;
  targetIdentityCount: number;
  targetServiceIds: string[];
  controlPlaneModes: ServiceJobControlPlaneMode[];
  displayAllocations: Array<'private_virtual_display' | 'shared_display' | 'ambient_display' | string>;
  unrecordedDisplayAllocationJobCount: number;
  lifecycleOnlyJobCount: number;
  attention: ServiceTraceContextAttention;
  latestTimestamp: string | null;
  [key: string]: unknown;
}

export interface ServiceTraceSummary {
  contextCount: number;
  hasTraceContext: boolean;
  namingWarningCount: number;
  browserCapabilityLaunches: ServiceTraceBrowserCapabilityLaunchSummary;
  displayAllocations: ServiceTraceDisplayAllocationSummary;
  profileLeaseWaits: ServiceTraceProfileLeaseWaitSummary;
  contexts: ServiceTraceSummaryContext[];
  [key: string]: unknown;
}

export interface ServiceTraceResponse {
  filters: Record<string, unknown>;
  events: ServiceEventRecord[];
  jobs: ServiceJobRecord[];
  incidents: ServiceIncidentRecord[];
  activity: Record<string, unknown>[];
  summary: ServiceTraceSummary;
  counts: Record<'events' | 'jobs' | 'incidents' | 'activity', number>;
  matched: Record<'events' | 'jobs' | 'incidents' | 'activity', number>;
  total: Record<'events' | 'jobs' | 'incidents', number>;
  [key: string]: unknown;
}

export interface ServiceTraceAttentionContextSummary {
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  browserId: string | null;
  profileId: string | null;
  sessionId: string | null;
  eventCount: number;
  jobCount: number;
  incidentCount: number;
  activityCount: number;
  attention: ServiceTraceContextAttention;
  [key: string]: unknown;
}

export interface ServiceTraceAttentionSummary {
  required: boolean;
  requiredCount: number;
  operatorRequiredCount: number;
  serviceRequiredCount: number;
  requiresOperator: boolean;
  requiresService: boolean;
  highestSeverity: 'none' | 'info' | 'warning' | string;
  reasons: string[];
  suggestedActions: string[];
  messages: string[];
  contexts: ServiceTraceAttentionContextSummary[];
  [key: string]: unknown;
}

export interface ServiceTraceDisplayAllocationContextClientSummary {
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  browserId: string | null;
  profileId: string | null;
  sessionId: string | null;
  displayAllocations: Array<'private_virtual_display' | 'shared_display' | 'ambient_display' | string>;
  unrecordedDisplayAllocationJobCount: number;
  jobCount: number;
  [key: string]: unknown;
}

export interface ServiceTraceDisplayAllocationClientSummary {
  total: number;
  recorded: number;
  unrecorded: number;
  privateVirtualDisplay: number;
  sharedDisplay: number;
  ambientDisplay: number;
  hasRecordedAllocations: boolean;
  hasUnrecordedAllocations: boolean;
  compactLabels: string[];
  allocations: ServiceTraceDisplayAllocation[];
  unrecordedJobIds: string[];
  contexts: ServiceTraceDisplayAllocationContextClientSummary[];
  [key: string]: unknown;
}

export interface ServiceTraceHandoffOptions {
  serviceName?: string | null;
  agentName?: string | null;
  taskName?: string | null;
  browserId?: string | null;
  profileId?: string | null;
  sessionId?: string | null;
  since?: string | null;
  limit?: number | null;
  /** Optional base URL used to produce an absolute HTTP trace URL. */
  baseUrl?: string | null;
}

export interface ServiceTraceHandoffSummary {
  filters: {
    serviceName: string | null;
    agentName: string | null;
    taskName: string | null;
    browserId: string | null;
    profileId: string | null;
    sessionId: string | null;
    since: string | null;
    limit: number;
  };
  query: Record<string, string | number>;
  cliCommand: string;
  httpPath: string;
  httpUrl: string | null;
  mcpToolName: 'service_trace';
  mcpToolArguments: {
    serviceName?: string;
    agentName?: string;
    taskName?: string;
    browserId?: string;
    profileId?: string;
    sessionId?: string;
    since?: string;
    limit: number;
  };
  recommendedNextStep: string;
}

export interface ServiceIncidentHandoffOptions {
  incidentId?: string | null;
  state?: ServiceIncidentState | string | null;
  severity?: ServiceIncidentSeverity | string | null;
  escalation?: ServiceIncidentEscalation | string | null;
  handlingState?: ServiceIncidentHandlingState | string | null;
  kind?: 'browser_health_changed' | 'reconciliation_error' | 'service_job_timeout' | 'service_job_cancelled' | string | null;
  browserId?: string | null;
  profileId?: string | null;
  sessionId?: string | null;
  serviceName?: string | null;
  agentName?: string | null;
  taskName?: string | null;
  since?: string | null;
  summary?: boolean | null;
  remediesOnly?: boolean | null;
  limit?: number | null;
  /** Optional base URL used to produce absolute HTTP incident URLs. */
  baseUrl?: string | null;
}

export interface ServiceIncidentHandoffSummary {
  filters: {
    incidentId: string | null;
    state: string | null;
    severity: string | null;
    escalation: string | null;
    handlingState: string | null;
    kind: string | null;
    browserId: string | null;
    profileId: string | null;
    sessionId: string | null;
    serviceName: string | null;
    agentName: string | null;
    taskName: string | null;
    since: string | null;
    summary: boolean;
    remediesOnly: boolean;
    limit: number;
  };
  query: Record<string, string | number | boolean>;
  cliCommand: string;
  activityCliCommand: string | null;
  httpPath: string;
  httpUrl: string | null;
  activityHttpPath: string | null;
  activityHttpUrl: string | null;
  mcpToolName: 'service_incidents';
  mcpToolArguments: {
    incidentId?: string;
    state?: string;
    severity?: string;
    escalation?: string;
    handlingState?: string;
    kind?: string;
    browserId?: string;
    profileId?: string;
    sessionId?: string;
    serviceName?: string;
    agentName?: string;
    taskName?: string;
    since?: string;
    summary?: boolean;
    remediesOnly?: boolean;
    limit: number;
  };
  mcpActivityResource: string | null;
  recommendedNextStep: string;
}

export interface ServiceObservabilityHttpOptions {
  baseUrl: string;
  fetch?: typeof globalThis.fetch;
  signal?: AbortSignal;
  headers?: Record<string, string>;
}

export interface ServiceQueryOptions extends ServiceObservabilityHttpOptions {
  query?: Record<string, string | number | boolean | null | undefined>;
}

export interface ServiceProfileLeaseDetailOptions extends ServiceObservabilityHttpOptions {
  id: string;
}

export interface ServiceProfileLeaseWatchOptions extends ServiceObservabilityHttpOptions {
  intervalMs?: number;
  count?: number;
}

export interface ServiceProfileLeaseMutationOptions extends ServiceProfileLeaseDetailOptions {
  leaseRevision: string;
  /** Secret issued by service leases register. The helper sends it only in Authorization. */
  profileCapability: string;
  expiresAt?: string;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceProfileLeaseRenewOptions extends ServiceProfileLeaseMutationOptions {
  expiresAt: string;
}

export interface ServiceProfileLeaseReconcilePlanOptions extends ServiceProfileLeaseMutationOptions {
  expiresAt: string;
  idempotencyKey?: string;
}

export interface ServiceProfileLeaseReconcileApplyOptions extends ServiceProfileLeaseDetailOptions {
  profileCapability: string;
  plan: ServiceProfileLeaseReconcilePlan;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceProfileLeaseRecoveryPlanOptions extends ServiceProfileLeaseMutationOptions {
  idempotencyKey?: string;
}

export interface ServiceProfileLeaseRecoveryApplyOptions extends ServiceProfileLeaseDetailOptions {
  profileCapability: string;
  plan: ServiceLeaseRecoveryAuthorization;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceProfileRecoveryPlanOptions extends ServiceObservabilityHttpOptions {
  profileId: string;
  profileCapability: string;
  expiresAt: string;
  idempotencyKey?: string;
  targetServiceIds?: string[];
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}
export interface ServiceProfileRepairPlanOptions extends ServiceObservabilityHttpOptions {
  id: string;
  profileCapability: string;
  expiresAt?: string;
  idempotencyKey?: string;
  targetServiceIds?: string[];
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}
export interface ServiceProfileRepairApplyOptions extends ServiceObservabilityHttpOptions {
  id: string;
  profileCapability: string;
  plan: ServiceProfileRecoveryPlan;
}
export interface ServiceProfileResetPlan extends Record<string, unknown> {
  schemaVersion: 'agent-browser.profile-reset-plan.v1';
  planId: string;
  resetId: string;
  profileId: string;
  producerBuildIdentity: ServiceProducerBuildIdentity;
  scope: 'runtime' | 'authentication' | 'profile_data';
  integritySeal: string;
}
export interface ServiceProfileResetReceipt extends Record<string, unknown> {
  schemaVersion: 'agent-browser.profile-reset-receipt.v1';
  resetId: string;
  planId: string;
  profileId: string;
  producerBuildIdentity: ServiceProducerBuildIdentity;
  scope: 'runtime' | 'authentication' | 'profile_data';
  terminalResult: string;
  browserCookiesErased: false;
}
export interface ServiceProfileResetPlanOptions extends ServiceObservabilityHttpOptions {
  id: string;
  profileCapability: string;
  scope: 'runtime' | 'authentication' | 'profile-data';
  targetServiceId?: string;
  expiresAt?: string;
  idempotencyKey?: string;
}
export interface ServiceProfileResetApplyOptions extends ServiceObservabilityHttpOptions {
  id: string;
  profileCapability: string;
  plan: ServiceProfileResetPlan;
}
export interface ServiceProfileResetPlanResponse { state: 'reset_available' | 'unavailable'; plan?: ServiceProfileResetPlan; reason?: string; trace: ServiceProfileLifecycleTrace; }
export interface ServiceProfileResetApplyResponse { receipt: ServiceProfileResetReceipt; replayed: boolean; trace: ServiceProfileLifecycleTrace; }
export interface ServiceProfileAcquireOptions extends ServiceObservabilityHttpOptions {
  profileId: string;
  profileCapability: string;
  expiresAt?: string;
  idempotencyKey?: string;
  targetServiceIds?: string[];
  automaticRecovery?: boolean;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}
export interface ServiceProfileRecoveryApplyOptions extends ServiceObservabilityHttpOptions {
  profileCapability: string;
  plan: ServiceProfileRecoveryPlan;
}
export interface ServiceProfileRecoveryStatusOptions extends ServiceObservabilityHttpOptions {
  recoveryId: string;
  profileCapability: string;
}

export interface ServiceMonitorQueryOptions extends ServiceQueryOptions {
  state?: 'active' | 'paused' | 'faulted';
  failedOnly?: boolean;
  summary?: boolean;
}

export interface ServiceIdOptions extends ServiceObservabilityHttpOptions {
  id: string;
}

export interface ServiceProfileMutationOptions extends ServiceIdOptions {
  profile: Record<string, unknown>;
}

export interface ServiceLoginProfileRegistrationOptions extends ServiceObservabilityHttpOptions {
  id: string;
  serviceName: string;
  loginId?: string;
  siteId?: string;
  targetServiceId?: string;
  targetServiceIds?: string[];
  authenticatedServiceIds?: string[];
  sharedServiceIds?: string[];
  targetReadiness?: ServiceProfileTargetReadiness[];
  readinessState?: ServiceProfileTargetReadiness['state'];
  readinessEvidence?: string;
  readinessRecommendedAction?: string;
  lastVerifiedAt?: string | null;
  freshnessExpiresAt?: string | null;
  name?: string;
  allocation?: string;
  keyring?: string;
  browserBuild?: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  persistent?: boolean;
  authenticated?: boolean;
  userDataDir?: string;
  profile?: Record<string, unknown>;
}

export interface ServiceExternalProfileRegistrationOptions extends ServiceObservabilityHttpOptions {
  id: string;
  serviceName: string;
  agentName?: string;
  loginId?: string;
  siteId?: string;
  targetServiceId?: string;
  targetServiceIds?: string[];
  accountId?: string;
  accountIds?: string[];
  sharedServiceIds?: string[];
  name?: string;
  profileOrigin?: 'external_byop' | 'external_observed' | string;
  allocation?: string;
  keyring?: string;
  browserBuild?: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  browserFamily?: string;
  browserVersion?: string;
  compatibilityEvidence?: string;
  compatibilityObservedAt?: string | null;
  compatibilitySource?: string;
  browserCompatibilityEvidence?: ServiceProfileBrowserCompatibilityEvidence[];
  persistent?: boolean;
  authenticated?: boolean;
  userDataDir: string;
  profile?: Record<string, unknown>;
}

export interface ServiceProfileReadinessMonitorRecipeOptions {
  id?: string;
  serviceName?: string;
  loginId?: string;
  siteId?: string;
  targetServiceId?: string;
  targetServiceIds?: string[];
  name?: string;
  intervalMs?: number;
  state?: ServiceMonitorRecord['state'];
  monitor?: Record<string, unknown>;
}

export interface ServiceProfileReadinessMonitorOptions
  extends ServiceObservabilityHttpOptions,
    ServiceProfileReadinessMonitorRecipeOptions {}

export interface ServiceProfileFreshnessUpdateOptions extends ServiceObservabilityHttpOptions {
  id: string;
  loginId?: string;
  siteId?: string;
  targetServiceId?: string;
  targetServiceIds?: string[];
  readinessState?: ServiceProfileTargetReadiness['state'];
  readinessEvidence?: string;
  readinessRecommendedAction?: string;
  lastVerifiedAt?: string | null;
  freshnessExpiresAt?: string | null;
  updateAuthenticatedServiceIds?: boolean;
}

export interface ServiceProfileReadinessSummary {
  /** True when at least one target explicitly needs detached manual profile seeding. */
  needsManualSeeding: boolean;
  /** True when any readiness row requires manual seeding before authenticated automation. */
  manualSeedingRequired: boolean;
  /** Target service or login IDs that need operator attention. */
  targetServiceIds: string[];
  /** Operator-facing recommended action codes returned by the service. */
  recommendedActions: string[];
}

export interface ServiceAccessPlanFreshnessUpdate {
  /** True when the plan selected a managed profile that can accept freshness evidence. */
  available: boolean;
  /** True when the caller should report bounded-probe evidence before authenticated work proceeds. */
  recommendedAfterProbe: boolean;
  /** Selected managed profile ID to update, or null when no profile was selected. */
  profileId: string | null;
  /** Target identities the freshness evidence should describe. */
  targetServiceIds: string[];
  http: {
    method: 'POST';
    route: string | null;
    routeTemplate: '/api/service/profiles/<id>/freshness';
    [key: string]: unknown;
  };
  mcp: {
    tool: 'service_profile_freshness_update';
    [key: string]: unknown;
  };
  client: {
    package: '@agent-browser/client/service-observability';
    helper: 'updateServiceProfileFreshness';
    [key: string]: unknown;
  };
  requestFields: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanServiceRequest {
  /** True when this planned tab request can be sent immediately. */
  available: boolean;
  /** True when the same request is recommended after manual seeding or challenge work completes. */
  recommendedAfterManualAction: boolean;
  /** True when the request is blocked until operator or provider work completes. */
  blockedByManualAction: boolean;
  /** True when site policy or challenge state denies the request. */
  blockedByPolicy: boolean;
  /** True when lifecycle or explicit-route admission blocks this acquisition. */
  blockedByAcquisition: boolean;
  /** Compatibility field. Current planners keep this false because lifecycle observations are not acquisition authority. */
  blockedByLifecycleOwner: boolean;
  /** Typed acquisition blocker when no request is available. */
  acquisitionBlocker: string | null;
  action: 'tab_new';
  /** Profile selected by the planner, or null when no managed profile matched. */
  selectedProfileId: string | null;
  /** Runtime profile selected, supplied, or recommended for the planned request. */
  runtimeProfile: string | null;
  /** Profile class associated with the planned runtime profile when known. */
  profileClass: 'default' | 'managed_one_time' | 'durable_named' | 'operator_supplied' | string | null;
  /** Lease policy the planner recommends for service-owned queue coordination. */
  profileLeasePolicy: 'wait';
  /** One-time profile recommendation copied from the access-plan decision. */
  oneTimeProfileRecommendation: ServiceAccessPlanOneTimeProfileRecommendation | null;
  /** No-launch CDP-free command availability for clients preparing lifecycle-only work. */
  cdpFreeAvailability: ServiceAccessPlanCdpFreeAvailability;
  /** Copyable POST /api/service/request payload for the planned tab request. */
  request: {
    action: 'tab_new';
    serviceName?: string;
    agentName?: string;
    taskName?: string;
    targetServiceIds?: string[];
    profileLeasePolicy: 'wait';
    browserId?: string;
    sessionName?: string;
    [key: string]: unknown;
  } | null;
  http: {
    method: 'POST';
    route: '/api/service/request';
    [key: string]: unknown;
  };
  mcp: {
    tool: 'service_request';
    [key: string]: unknown;
  };
  client: {
    package: '@agent-browser/client/service-request';
    helper: 'requestServiceTab';
    [key: string]: unknown;
  };
  requestFields: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanOneTimeProfileRecommendation {
  state: 'planned' | 'warning' | string;
  code: 'managed_one_time_profile_planned' | 'arbitrary_runtime_profile_for_one_time_handoff' | string;
  runtimeProfile: string;
  profileClass: 'managed_one_time' | 'operator_supplied' | string;
  profileOrigin?: 'agent_browser_owned' | string;
  requestedRuntimeProfile?: string;
  recommendedProfileClass?: 'managed_one_time' | string;
  recommendedProfileId?: string;
  persistent?: boolean;
  message?: string;
  [key: string]: unknown;
}

export interface ServiceAccessPlanCdpFreeAvailability {
  /** True when the access plan requires the lifecycle-only CDP-free launch path. */
  applies: boolean;
  controlPlaneMode: 'cdp_free';
  lifecycleOnly: boolean;
  cdpAttachmentAllowed: boolean;
  supportedOperations: string[];
  unsupportedOperations: string[];
  unsupportedCommands: string[];
  availableCommands: string[];
  hasUnsupportedCommandList: boolean;
  client: {
    package: '@agent-browser/client/service-request';
    summaryHelper: 'summarizeServiceCdpFreeLaunchAvailability';
    predicateHelper: 'isServiceCdpFreeActionAvailable';
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface ServiceAccessPlanPostSeedingProbe {
  /** True when a selected managed profile and target identity are available for post-close verification. */
  available: boolean;
  /** True when this plan recommends running the probe after detached seeding browser close. */
  recommendedAfterClose: boolean;
  /** Selected managed profile ID to verify, or null when no profile was selected. */
  profileId: string | null;
  /** Primary target identity to verify, or null when no target was requested. */
  targetServiceId: string | null;
  /** Target identities the probe evidence should describe. */
  targetServiceIds: string[];
  /** Bounded checks the recipe performs before writing freshness. */
  boundedChecks: string[];
  http: {
    method: 'POST';
    route: string | null;
    routeTemplate: '/api/service/profiles/<id>/freshness';
    [key: string]: unknown;
  };
  mcp: {
    tool: 'service_profile_freshness_update';
    [key: string]: unknown;
  };
  client: {
    package: '@agent-browser/client/service-observability';
    helper: 'verifyServiceProfileSeeding';
    [key: string]: unknown;
  };
  serviceClientExample: {
    package: 'agent-browser-service-client-example';
    script: 'examples/service-client/post-seeding-probe.mjs';
    command: string | null;
    [key: string]: unknown;
  };
  cli: {
    command: string | null;
    [key: string]: unknown;
  };
  requestFields: string[];
  notes: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanPostSeedingProbeRunOptions extends ServiceObservabilityHttpOptions {
  accessPlan: ServiceAccessPlanResponse;
  url?: string;
  expectedUrlIncludes?: string;
  expectedTitleIncludes?: string;
  freshnessExpiresAt?: string | null;
  readinessEvidence?: string;
  jobTimeoutMs?: number;
}

export interface ServiceAccessPlanPostSeedingProbeRunResult {
  recipe: ServiceAccessPlanPostSeedingProbe;
  lookup: ServiceProfileLookupResponse;
  tab: Record<string, unknown>;
  observed: {
    url: string;
    title: string;
  };
  checks: {
    fresh: boolean;
    passed: string[];
    failed: string[];
  };
  freshness: ServiceProfileUpsertResponse;
  [key: string]: unknown;
}

export interface ServiceAccessPlanMonitorRunDue {
  /** True when the access plan found matching due active monitors. */
  available: boolean;
  /** True when this plan recommends running due monitors before using the selected profile. */
  recommendedBeforeUse: boolean;
  /** Matching due monitor IDs from monitorFindings. */
  monitorIds: string[];
  /** Matching due monitor IDs that have never been checked. */
  neverCheckedMonitorIds: string[];
  /** Target identities covered by the due monitor set. */
  targetServiceIds: string[];
  http: {
    method: 'POST';
    route: '/api/service/monitors/run-due';
    [key: string]: unknown;
  };
  mcp: {
    tool: 'service_monitors_run_due';
    [key: string]: unknown;
  };
  client: {
    package: '@agent-browser/client/service-observability';
    helper: 'runServiceAccessPlanMonitorRunDue';
    [key: string]: unknown;
  };
  fallbackClient: {
    package: '@agent-browser/client/service-observability';
    helper: 'runDueServiceMonitors';
    [key: string]: unknown;
  };
  cli: {
    command: 'agent-browser service monitors run-due';
    [key: string]: unknown;
  };
  requestFields: string[];
  notes: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanMonitorRunDueOptions extends ServiceObservabilityHttpOptions {
  accessPlan: ServiceAccessPlanResponse;
}

export interface ServiceAccessPlanBrowserCapabilityPreflight {
  /** True when the access plan selected a browser build that can be preflighted. */
  available: boolean;
  /** True when registry evidence exists and preflight is recommended before browser use. */
  recommendedBeforeUse: boolean;
  reason:
    | 'browser_capability_evidence_available'
    | 'browser_build_selected_without_registry_evidence'
    | 'browser_build_unavailable'
    | string;
  selectedProfileId: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  request: ServiceBrowserCapabilityPreflightOptions;
  http: {
    method: 'GET';
    route: '/api/service/browser-capability/preflight';
    [key: string]: unknown;
  };
  mcp: {
    tool: 'service_browser_capability_preflight';
    [key: string]: unknown;
  };
  client: {
    package: '@agent-browser/client/service-observability';
    helper: 'runServiceAccessPlanBrowserCapabilityPreflight';
    fallbackHelper: 'getServiceBrowserCapabilityPreflight';
    [key: string]: unknown;
  };
  cli: {
    command: string | null;
    [key: string]: unknown;
  };
  requestFields: string[];
  notes: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanBrowserCapabilityPreflightRunOptions extends ServiceObservabilityHttpOptions {
  accessPlan: ServiceAccessPlanResponse;
}

export interface ServiceAccessPlanProfileAllocationOptions extends ServiceObservabilityHttpOptions {
  accessPlan: ServiceAccessPlanResponse;
}

export interface ServiceAccessPlanMonitorRunDueSummary {
  targetServiceIds: string[];
  matched: number;
  monitorIds: string[];
  resultStates: string[];
  staleProfileIds: string[];
  freshTargetServiceIds: string[];
  expiredTargetServiceIds: string[];
  unverifiedTargetServiceIds: string[];
  succeeded: boolean;
  failed: boolean;
  recommendedAction:
    | 'use_selected_profile'
    | 'probe_target_auth_or_reseed_if_needed'
    | 'verify_or_seed_profile_before_authenticated_work'
    | 'inspect_monitor_results'
    | string;
  matchingResults: ServiceMonitorRunDueResult[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanMonitorFindings {
  profileReadinessAttentionRequired: boolean;
  profileReadinessProbeDue: boolean;
  profileReadinessIncidentIds: string[];
  profileReadinessMonitorIds: string[];
  profileReadinessDueMonitorIds: string[];
  profileReadinessNeverCheckedMonitorIds: string[];
  profileReadinessResults: string[];
  targetServiceIds: string[];
  dueTargetServiceIds: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanDecision {
  recommendedAction: string;
  attention: ServiceAccessPlanAttention;
  browserHost: string | null;
  launchPosture: ServiceAccessPlanLaunchPosture;
  profileReuse: ServiceAccessPlanProfileReuse;
  profileAccess: ServiceProfileAccessEvaluation;
  oneTimeProfileRecommendation: ServiceAccessPlanOneTimeProfileRecommendation | null;
  interactionMode: string | null;
  challengePolicy: string | null;
  profileId: string | null;
  manualActionRequired: boolean;
  manualSeedingRequired: boolean;
  monitorAttentionRequired: boolean;
  monitorProbeDue: boolean;
  providerIds: string[];
  challengeIds: string[];
  freshnessUpdate: ServiceAccessPlanFreshnessUpdate;
  postSeedingProbe: ServiceAccessPlanPostSeedingProbe;
  monitorRunDue: ServiceAccessPlanMonitorRunDue;
  browserCapabilityPreflight: ServiceAccessPlanBrowserCapabilityPreflight;
  serviceRequest: ServiceAccessPlanServiceRequest;
  namingWarnings: ServiceNamingWarning[];
  hasNamingWarning: boolean;
  reasons: string[];
  [key: string]: unknown;
}

export type ServiceProfileAccessMode = 'shared-local' | 'restricted' | 'exclusive';
export type ServiceProfileIdentityAssurance =
  | 'self-declared'
  | 'authenticated-ingress'
  | 'registered-capability'
  | 'operator'
  | 'unknown';

export interface ServiceProfileAccessPolicy {
  schemaVersion: 'agent-browser.profile-access-policy.v1';
  profileId: string;
  mode: ServiceProfileAccessMode;
  revision: number;
  state: 'active' | 'draining';
  defaultPermissions: string[];
  grants: Array<{
    subjectId: string;
    minimumAssurance: ServiceProfileIdentityAssurance;
    permissions: string[];
  }>;
  drain: Record<string, unknown> | null;
  updatedAt: string;
}

export interface ServiceProfileAccessDecision {
  schemaVersion: 'agent-browser.profile-access-decision.v1';
  decisionId: string;
  subject: {
    subjectId: string | null;
    assurance: ServiceProfileIdentityAssurance;
    connectionInstanceId: string | null;
  };
  resource: { profileId: string | null; resourceKey: string };
  operation: string;
  policyRevision: number;
  allowed: boolean;
  missingPermission: string | null;
  blockingOccupancy: string[];
  nextAction: {
    action: string;
    executable: boolean;
    request: Record<string, unknown> | null;
  };
}

export interface ServiceProfileAccessEvaluation {
  policy: ServiceProfileAccessPolicy;
  decision: ServiceProfileAccessDecision;
}

export interface ServiceAccessPlanProfileReuse {
  recommendedAction:
    | 'register_or_select_profile'
    | 'seed_profile_before_reuse'
    | 'reuse_existing_browser'
    | 'wait_for_profile_lease'
    | 'wait_for_foreign_principal'
    | 'authenticate_for_profile_reuse'
    | 'lifecycle_profile_identity_inconsistent'
    | 'launch_new_browser'
    | 'blocked_by_explicit_session_route'
    | string;
  selectedProfileId: string | null;
  reusableBrowserId: string | null;
  reusableSessionName: string | null;
  reusableBrowserIds: string[];
  compatibleLiveBrowserCount: number;
  sameProfileLiveBrowserCount: number;
  sameProfileLiveBrowserIds: string[];
  activeLeaseSessionIds: string[];
  foreignPrincipalSessionIds?: string[];
  principalBoundSessionIds?: string[];
  profileMismatchBrowserIds?: string[];
  blockingIdentityAxes?: string[];
  activeLeaseCount: number;
  duplicatePressure: boolean;
  profileLeasePolicy: 'wait' | string;
  browserHost: string | null;
  viewStreamProvider: string | null;
  controlInputProvider: string | null;
  displayIsolation: string | null;
  reasons: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanLaunchPosture {
  browserHost: string;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  browserBuildSource:
    | 'request'
    | 'site_policy'
    | 'profile_default'
    | 'browser_preference_binding'
    | 'requires_cdp_free'
    | 'service_default'
    | string;
  source: 'request' | 'site_policy' | 'profile_default' | 'service_default' | string;
  viewStreamProvider:
    | 'cdp_screencast'
    | 'chrome_tab_webrtc'
    | 'virtual_display_webrtc'
    | 'novnc'
    | 'rdp_gateway'
    | 'external_url'
    | string;
  viewStreamProviderSource: 'request' | 'site_policy' | 'service_default' | string;
  controlInputProvider:
    | 'cdp_input'
    | 'webrtc_input'
    | 'vnc_input'
    | 'manual_attached_desktop'
    | string;
  controlInputProviderSource: 'request' | 'site_policy' | 'view_stream' | string;
  displayIsolation: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string | null;
  headed: boolean;
  remoteViewRecommended: boolean;
  requiresCdpFree: boolean;
  cdpAttachmentAllowed: boolean;
  detachedFirstLoginRequired: boolean;
  attachableAfterSeeding: boolean;
  rationale: string[];
  browserBuildSelection: ServiceAccessPlanBrowserBuildSelection;
  [key: string]: unknown;
}

export interface ServiceAccessPlanBrowserBuildSelection {
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  source:
    | 'request'
    | 'site_policy'
    | 'profile_default'
    | 'browser_preference_binding'
    | 'requires_cdp_free'
    | 'service_default'
    | string;
  evidenceSource:
    | 'operator_request'
    | 'site_policy'
    | 'selected_profile'
    | 'service.browserCapabilityRegistry'
    | 'site_policy_requires_cdp_free'
    | 'service_default'
    | string;
  summary: string;
  operatorOverride: boolean;
  requiresCdpFree: boolean;
  selectedProfileId: string | null;
  selectedProfileBrowserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  selectedPreferenceBindingId: string | null;
  selectedPreferenceBindingReason: string | null;
  profileCompatibility: {
    status:
      | 'no_selected_profile'
      | 'not_declared'
      | 'incompatible_or_mixed'
      | 'compatible'
      | 'present_without_boolean_result'
      | string;
    reason: string;
    selectedProfileId: string | null;
    matchingIds: string[];
    compatibleIds: string[];
    incompatibleIds: string[];
    count: number;
    [key: string]: unknown;
  };
  validationEvidence: {
    status: 'missing' | 'failed_or_mixed' | 'passed' | 'present' | string;
    reason: string;
    matchingIds: string[];
    passedIds: string[];
    failedIds: string[];
    count: number;
    [key: string]: unknown;
  };
  [key: string]: unknown;
}

export interface ServiceAccessPlanAttention {
  required: boolean;
  owner: 'none' | 'service' | 'operator' | 'provider' | 'client' | string;
  severity: 'info' | 'warning' | 'blocking' | string;
  reason: string;
  title: string;
  message: string;
  suggestedActions: string[];
  presentation: 'client_decides' | string;
  [key: string]: unknown;
}

export interface ServiceProfileIdentityMatchOptions {
  /** Calling service name, for example "JournalDownloader" or "CanvaCLI". */
  serviceName?: string;
  /** Desired login identity or site login scope, for example "acs" or "canva". */
  loginId?: string;
  /** Desired site identity alias. Treated like a target service ID for profile selection. */
  siteId?: string;
  /** Desired target site or identity provider, for example "google", "microsoft", or "canva". */
  targetServiceId?: string;
  /** Desired account identity within a target site, for example an email address, tenant slug, or username. */
  accountId?: string;
  /** Optional browser-build preference for profile selection and launch routing. */
  browserBuild?: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  /** Target URL used to derive a site policy and target-service identity when possible. */
  url?: string;
  /** Additional desired login identities. */
  loginIds?: string[];
  /** Additional desired site identities. */
  siteIds?: string[];
  /** Additional desired target site or identity-provider IDs. */
  targetServiceIds?: string[];
  /** Additional desired account identities. */
  accountIds?: string[];
  /** Exact registered profile ID. */
  profileId?: string;
  /** Exact profile name or catalog alias. */
  profileName?: string;
  /** Website hostname, for example "x.com". */
  hostname?: string;
  /** Requested authentication catalog state. */
  authenticationState?: string;
  /** Requested target freshness state. */
  freshnessState?: string;
  /** Exact catalog tag. */
  tag?: string;
  /** Free-text search across safe profile catalog metadata. */
  search?: string;
}

export interface ServiceProfileIdentityMatchResult {
  profile: ServiceProfileRecord | null;
  reason: 'authenticated_target' | 'account_match' | 'target_match' | 'service_allow_list' | 'browser_build_default' | null;
  matchedField: 'authenticatedServiceIds' | 'accountIds' | 'targetServiceIds' | 'sharedServiceIds' | 'browserBuild' | null;
  matchedIdentity: string | null;
}

export interface ServiceProfileIdentityLookupOptions extends ServiceQueryOptions, ServiceProfileIdentityMatchOptions {
  /** Optional explicit profile ID whose readiness rows should be included with the lookup response. */
  readinessProfileId?: string;
}

export interface ServiceAccessPlanOptions extends ServiceProfileIdentityLookupOptions {
  /** Ephemeral capability proving the principal that owns the selected profile. Sent only as a bearer header. */
  profileCapability?: string;
  /** Stable caller-selected subject ID used for ordinary shared-local attribution. */
  clientSubjectId?: string;
  /** Caller-declared assurance hint. The service derives effective assurance from trusted ingress state. */
  identityAssurance?: ServiceIdentityAssurance;
  /** Calling agent name for multi-agent traceability. */
  agentName?: string;
  /** Caller task name for queue and trace debugging. */
  taskName?: string;
  /** Explicit daemon session lane to preserve in the planned browser request. */
  sessionName?: string;
  /** Optional browser-host posture hint for the planned service request. */
  browserHost?: 'local_headless' | 'local_headed' | 'docker_headed' | 'remote_headed' | 'cloud_provider' | 'attached_existing' | string;
  /** Optional view stream provider hint for the planned service request. */
  viewStreamProvider?: 'cdp_screencast' | 'chrome_tab_webrtc' | 'virtual_display_webrtc' | 'novnc' | 'rdp_gateway' | 'external_url' | string;
  /** Optional control input provider hint for the planned service request. */
  controlInputProvider?: 'cdp_input' | 'webrtc_input' | 'vnc_input' | 'manual_attached_desktop' | string;
  /** Optional display allocation hint for remote-headed planned requests. */
  displayIsolation?: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string;
  /** Optional site-policy ID when the caller wants a specific policy recommendation. */
  sitePolicyId?: string;
  /** Optional challenge ID when planning around one retained challenge. */
  challengeId?: string;
  /** Optional explicit runtime profile. Existing profiles win selection; unknown one-time profiles produce a managed-one-time recommendation warning. */
  runtimeProfile?: string;
}

export interface ServiceProfileAcquisitionOptions extends ServiceAccessPlanOptions {
  /** Optional fallback profile ID to register when the access plan has no selected profile. */
  registerProfileId?: string;
  /** Optional user-data directory for the fallback profile registration. */
  profileUserDataDir?: string;
  /** Whether fallback registration should mark requested targets authenticated. Defaults to registerServiceLoginProfile behavior. */
  registerAuthenticated?: boolean;
  /** Add the standard retained profile-readiness monitor after fallback registration. */
  registerReadinessMonitor?: boolean;
  /** Run access-plan-recommended due profile-readiness monitors before returning the final plan. */
  runDueReadinessMonitor?: boolean;
  /** Run the browser-capability preflight recipe advertised by the final access plan before returning. */
  runBrowserCapabilityPreflight?: boolean;
  /** Optional monitor ID for the retained profile-readiness monitor. */
  readinessMonitorId?: string;
  /** Optional monitor interval in milliseconds. */
  readinessMonitorIntervalMs?: number;
  /** Optional display name for fallback profile registration. */
  profileName?: string;
  /** Additional profile fields to merge into fallback profile registration. */
  profile?: Record<string, unknown>;
}

export interface ServiceProfileAcquisitionResult {
  initialAccessPlan: ServiceAccessPlanResponse;
  accessPlan: ServiceAccessPlanResponse;
  selectedProfile: ServiceProfileRecord | null;
  profileRegistration: ServiceProfileUpsertResponse | null;
  profileReadinessMonitor: ServiceMonitorUpsertResponse | null;
  monitorRunDue: ServiceMonitorRunDueResponse | null;
  monitorRunDueSummary: ServiceAccessPlanMonitorRunDueSummary | null;
  browserCapabilityPreflight: ServiceBrowserCapabilityPreflightResponse | null;
  registered: boolean;
  monitorRegistered: boolean;
  monitorRunDueRan: boolean;
  browserCapabilityPreflightRan: boolean;
}

export interface ServiceAccessPlanAttentionSummary {
  required: boolean;
  owner: string | null;
  severity: string | null;
  reason: string | null;
  message: string | null;
  suggestedActions: string[];
}

export interface ServiceProfileAcquisitionCdpFreeAvailabilitySummary {
  applies: boolean;
  availableCommands: string[];
  unsupportedCommands: string[];
  supportedOperations: string[];
  unsupportedOperations: string[];
  summaryHelper: string | null;
  predicateHelper: string | null;
}

export interface ServiceProfileAcquisitionSummary {
  selectedProfileId: string | null;
  registered: boolean;
  monitorRegistered: boolean;
  monitorRunDueRan: boolean;
  browserCapabilityPreflightRan: boolean;
  initialRecommendedAction: string | null;
  refreshedRecommendedAction: string | null;
  browserCapabilityPreflightApplied: boolean | null;
  browserCapabilityPreflightReason: string | null;
  monitorRunDueChecked: number | null;
  monitorRunDueFailed: number | null;
  monitorRunDueRecommendedAction: string | null;
  monitorRunDueFreshTargetServiceIds: string[];
  monitorRunDueStaleProfileIds: string[];
  cdpFreeAvailability: ServiceProfileAcquisitionCdpFreeAvailabilitySummary | null;
  initialAttention: ServiceAccessPlanAttentionSummary | null;
  refreshedAttention: ServiceAccessPlanAttentionSummary | null;
}

export interface ServiceProfileLookupQuery {
  serviceName: string | null;
  targetServiceIds: string[];
  accountIds: string[];
  url: string | null;
  readinessProfileId: string | null;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  profileIds: string[];
  profileNames: string[];
  hostnames: string[];
  authenticationStates: string[];
  freshnessStates: string[];
  tags: string[];
  search: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileLookupMatch {
  profileId: string;
  profile: ServiceProfileRecord;
  reason:
    | 'authenticated_target'
    | 'account_match'
    | 'profile_id'
    | 'profile_name'
    | 'alias'
    | 'login_id'
    | 'origin'
    | 'target_match'
    | 'tag'
    | 'authentication_state'
    | 'freshness_state'
    | 'service_allow_list'
    | 'free_text'
    | 'browser_build'
    | string;
  matchedField: string | null;
  matchedIdentity: string | null;
  [key: string]: unknown;
}

export interface ServiceProfileLookupCandidate extends ServiceProfileLookupMatch {
  rank: number;
  profileSource: ServiceProfileSourceRecord;
  allocation: ServiceProfileAllocation | null;
  recommendation: {
    action: 'launch' | 'add_tab' | 'view' | 'seed' | 'wait' | 'inspect_holder' | string;
    routeAvailable: boolean;
    serviceRequest: Record<string, unknown>;
    dashboardUrl: string;
    [key: string]: unknown;
  };
}

export interface ServiceProfileLookupNotFound {
  code: 'profile_not_found' | string;
  message: string;
  nextActions: string[];
  [key: string]: unknown;
}

export interface ServiceProfileLookupResponse {
  /** Versioned deterministic discovery contract shared by CLI, HTTP, and MCP. */
  schemaVersion: 'service-profile-discovery.v1' | string;
  /** Explicit discovery result. Unknown identities return not_found and never a generic default. */
  status: 'matched' | 'not_found';
  /** Normalized lookup query after login, site, and target aliases have been folded together. */
  query: ServiceProfileLookupQuery;
  /** Every matching profile in deterministic best-first order. */
  rankedProfiles: ServiceProfileLookupCandidate[];
  /** Copyable action recommendation for the selected profile. */
  selectedRecommendation: ServiceProfileLookupCandidate['recommendation'] | null;
  /** Server-selected profile, or null when agent-browser has no suitable managed profile. */
  selectedProfile: ServiceProfileRecord | null;
  /** Provenance for the selected profile after config, runtime observation, and persisted state are layered. */
  selectedProfileSource: ServiceProfileSourceRecord | null;
  /** Match metadata explaining the selected profile and selector reason. */
  selectedProfileMatch: ServiceProfileLookupMatch | null;
  /** Optional no-launch readiness rows for the selected or requested readiness profile. */
  readiness: ServiceProfileReadinessResponse | null;
  /** Compact manual-seeding summary suitable for operator UI or logs. */
  readinessSummary: ServiceProfileReadinessSummary;
  /** Operator-ready detached profile seeding handoff when readiness requires manual seeding. */
  seedingHandoff: ServiceProfileSeedingHandoffResponse | null;
  /** Structured miss details and safe next actions when status is not_found. */
  notFound: ServiceProfileLookupNotFound | null;
  [key: string]: unknown;
}

export interface ServiceAccessPlanQuery extends ServiceProfileLookupQuery {
  agentName: string | null;
  taskName: string | null;
  sitePolicyId: string | null;
  challengeId: string | null;
  runtimeProfile: string | null;
  browserHost: 'local_headless' | 'local_headed' | 'docker_headed' | 'remote_headed' | 'cloud_provider' | 'attached_existing' | string | null;
  viewStreamProvider:
    | 'cdp_screencast'
    | 'chrome_tab_webrtc'
    | 'virtual_display_webrtc'
    | 'novnc'
    | 'rdp_gateway'
    | 'external_url'
    | string
    | null;
  controlInputProvider: 'cdp_input' | 'webrtc_input' | 'vnc_input' | 'manual_attached_desktop' | string | null;
  displayIsolation: 'private_virtual_display' | 'shared_display' | 'ambient_display' | string | null;
  namingWarnings: ServiceNamingWarning[];
  hasNamingWarning: boolean;
}

export interface ServiceSitePolicySource {
  id: string;
  source: 'config' | 'persisted_state' | 'builtin';
  matchedBy: 'explicit_site_policy_id' | 'target_service_id' | 'profile_site_policy_id';
  overrideable: boolean;
  precedence: Array<'config' | 'persisted_state' | 'builtin'>;
  [key: string]: unknown;
}

export interface ServiceAccessPlanBrowserCapabilityEvidence {
  advisory: true;
  routingApplied: boolean;
  routingScope: 'none' | 'access_plan_recommendation';
  source: 'service.browserCapabilityRegistry';
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | null;
  browserBuildLabel: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | null;
  selectedProfileId: string | null;
  selectedPreferenceBinding: Record<string, unknown> | null;
  targetServiceIds: string[];
  accountIds: string[];
  serviceName: string | null;
  taskName: string | null;
  generatedAt: string | null;
  browserHosts: Array<Record<string, unknown>>;
  browserExecutables: Array<Record<string, unknown>>;
  browserCapabilities: Array<Record<string, unknown>>;
  profileCompatibility: Array<Record<string, unknown>>;
  browserPreferenceBindings: Array<Record<string, unknown>>;
  validationEvidence: Array<Record<string, unknown>>;
  counts: {
    browserHosts: number;
    browserExecutables: number;
    browserCapabilities: number;
    profileCompatibility: number;
    browserPreferenceBindings: number;
    validationEvidence: number;
    [key: string]: unknown;
  };
  notes: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanProfileSelection {
  status: 'selected' | 'rejected' | 'not_found';
  reason: string | null;
  effect: 'no_effect';
  selectedProfileId: string | null;
  rejectedProfileId: string | null;
  compatibilityIds: string[];
  [key: string]: unknown;
}

export interface ServiceAccessPlanResponse {
  /** Normalized access-plan query after login, site, and target aliases have been folded together. */
  query: ServiceAccessPlanQuery;
  /** Server-selected profile, or null when agent-browser has no suitable managed profile. */
  selectedProfile: ServiceProfileRecord | null;
  /** Typed no-effect result for capability-aware retained-profile selection. */
  profileSelection: ServiceAccessPlanProfileSelection;
  /** Provenance for the selected profile after config, runtime observation, and persisted state are layered. */
  selectedProfileSource: ServiceProfileSourceRecord | null;
  /** Match metadata explaining the selected profile and selector reason. */
  selectedProfileMatch: ServiceProfileLookupMatch | null;
  /** Optional no-launch readiness rows for the selected or requested readiness profile. */
  readiness: ServiceProfileReadinessResponse | null;
  /** Compact manual-seeding summary suitable for operator UI or logs. */
  readinessSummary: ServiceProfileReadinessSummary;
  /** Operator-ready detached profile seeding handoff when readiness requires manual seeding. */
  seedingHandoff: ServiceProfileSeedingHandoffResponse | null;
  /** Active monitor findings relevant to this access-plan request. */
  monitorFindings: ServiceAccessPlanMonitorFindings;
  /** Site policy selected for this request, or null when none matches. */
  sitePolicy: ServiceSitePolicyRecord | null;
  /** Provenance for the selected site policy after config, persisted state, and built-ins are layered. */
  sitePolicySource: ServiceSitePolicySource | null;
  /** Enabled providers relevant to the selected profile, site policy, or challenge. */
  providers: ServiceProviderRecord[];
  /** Retained non-resolved challenges or the explicit requested challenge. */
  challenges: ServiceChallengeRecord[];
  /** Advisory browser capability registry evidence relevant to this no-launch plan. */
  browserCapabilityEvidence: ServiceAccessPlanBrowserCapabilityEvidence;
  /** Service-owned recommendation before any browser launch or control request. */
  decision: ServiceAccessPlanDecision;
  [key: string]: unknown;
}

export interface ServiceBrowserCapabilityLaunchDecision {
  applied: boolean;
  reason: string;
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  profileId: string | null;
  bindingId?: string | null;
  hostId?: string | null;
  executableId?: string | null;
  capabilityId?: string | null;
  executablePath?: string | null;
  profileCompatibilityIds?: string[];
  validationEvidenceIds?: string[];
  warnings?: string[];
  [key: string]: unknown;
}

export interface ServiceBrowserCapabilityPreflightRequestEcho {
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string | null;
  profileId: string | null;
  headless: boolean;
  cdpFree: boolean;
  serviceName: string | null;
  agentName: string | null;
  taskName: string | null;
  targetServiceIds: string[];
  accountIds: string[];
  url: string | null;
  [key: string]: unknown;
}

export interface ServiceBrowserCapabilityPreflightResponse {
  preflight: true;
  wouldLaunch: false;
  wouldApplyExecutable: boolean;
  browserCapabilityLaunch: ServiceBrowserCapabilityLaunchDecision;
  request: ServiceBrowserCapabilityPreflightRequestEcho;
  selectedExecutablePath: string | null;
  [key: string]: unknown;
}

export interface ServiceSessionMutationOptions extends ServiceIdOptions {
  session: Record<string, unknown>;
}

export interface ServiceSitePolicyMutationOptions extends ServiceIdOptions {
  sitePolicy: Record<string, unknown>;
}

export interface ServiceProviderMutationOptions extends ServiceIdOptions {
  provider: Record<string, unknown>;
}

export interface ServiceBrowserCapabilityRegistryUpsertOptions extends ServiceIdOptions {
  collection: ServiceBrowserCapabilityRegistryCollection;
  record: Record<string, unknown>;
}

export interface ServiceBrowserPreferenceBindingOptions extends ServiceQueryOptions {
  /** Optional binding ID. When omitted, the helper derives one from build, filters, and executable. */
  id?: string;
  /** Browser build selected by this preference. */
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  /** Preferred executable ID from service.browserCapabilityRegistry.browserExecutables. */
  preferredExecutableId: string;
  /** Optional preferred host ID. The launch gate can also derive this from the executable record. */
  preferredHostId?: string | null;
  /** Optional preferred capability ID. The launch gate can derive this from host and executable. */
  preferredCapabilityId?: string | null;
  /** Desired target site or identity provider. */
  targetServiceId?: string;
  /** Desired site identity alias. */
  siteId?: string;
  /** Desired login identity alias. */
  loginId?: string;
  /** Additional target identities. */
  targetServiceIds?: string[];
  /** Desired account identity within the target site. */
  accountId?: string;
  /** Additional account identities. */
  accountIds?: string[];
  /** Optional calling service filter. */
  serviceName?: string;
  /** Additional calling service filters. */
  serviceNames?: string[];
  /** Optional caller task filter. */
  taskName?: string;
  /** Additional task filters. */
  taskNames?: string[];
  /** Binding priority. Defaults to 100. */
  priority?: number;
  /** Human-readable routing reason. */
  reason?: string;
  /** Additional record fields merged last. */
  record?: Record<string, unknown>;
}

export interface ServiceBrowserPreferenceCommandOptions {
  browserBuild?: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  targetServiceId?: string;
  siteId?: string;
  loginId?: string;
  targetServiceIds?: string[];
  accountId?: string;
  accountIds?: string[];
  serviceName?: string;
  serviceNames?: string[];
  taskName?: string;
  taskNames?: string[];
  reason?: string;
}

export interface ServiceBrowserPreferenceCommandSuggestion {
  executableId: string;
  browserBuild: string;
  hostId: string | null;
  capabilityId: string | null;
  executablePath: string | null;
  source: string | null;
  fresh: boolean | null;
  tags: string[];
  existingBindingIds: string[];
  copyable: boolean;
  command: string;
}

export interface ServiceBrowserPreferenceCommandSummary {
  copyable: boolean;
  requested: {
    browserBuild: string | null;
    targetServiceIds: string[];
    accountIds: string[];
    serviceNames: string[];
    taskNames: string[];
    reason: string;
  };
  counts: {
    browserExecutables: number;
    matchingExecutables: number;
    browserPreferenceBindings: number;
  };
  suggestions: ServiceBrowserPreferenceCommandSuggestion[];
  recommendedNextStep: string;
}

export interface ServiceBrowserCapabilityPreflightOptions extends ServiceAccessPlanOptions {
  /** Requested browser build to preflight. */
  browserBuild: 'stock_chrome' | 'chromiumQ' | 'cdp_free_headed' | string;
  /** Explicit managed runtime profile id. */
  runtimeProfile?: string;
  /** Explicit custom user-data directory. */
  profile?: string;
  /** Whether the launch would be headless when CDP attachment is allowed. */
  headless?: boolean;
  /** Set true to preflight headed launch posture. */
  headed?: boolean;
  /** Set true to preflight CDP-free headed posture. */
  cdpFree?: boolean;
  /** Set true when the target site requires CDP-free operation. */
  requiresCdpFree?: boolean;
  /** Set false when CDP attachment is not allowed. */
  cdpAttachmentAllowed?: boolean;
}

export interface ServiceRemoteViewRoutePreflightOptions extends ServiceObservabilityHttpOptions {
  displayAllocationId?: string;
  routeId?: string;
  remoteViewRouteId?: string;
  routePoolEntryId?: string;
  browserId?: string;
  sessionName?: string;
  streamId?: string;
  viewStreamProvider?: string;
  provider?: string;
  providerMode?: string;
  frameUrl?: string;
  externalUrl?: string;
  connectionId?: string;
  connectionName?: string;
  routeDescriptor?: Record<string, unknown>;
  routePoolEntry?: Record<string, unknown>;
  routePool?: Record<string, unknown>[];
  serviceName?: string;
  agentName?: string;
  taskName?: string;
  jobTimeoutMs?: number;
  query?: Record<string, string | number | boolean | null | undefined>;
}

export interface ServiceMonitorMutationOptions extends ServiceIdOptions {
  monitor: Record<string, unknown>;
}

export interface ServiceMonitorTriageOptions extends ServiceIdOptions {
  by?: string;
  note?: string;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceRemediesApplyOptions extends ServiceObservabilityHttpOptions {
  escalation?: 'browser_degraded' | 'monitor_attention' | 'os_degraded_possible';
  by?: string;
  note?: string;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceJobCancelOptions extends ServiceObservabilityHttpOptions {
  jobId: string;
}

export interface ServiceBrowserRetryOptions extends ServiceObservabilityHttpOptions {
  browserId: string;
  by?: string;
  note?: string;
  serviceName?: string;
  agentName?: string;
  taskName?: string;
}

export interface ServiceIncidentMutationOptions extends ServiceObservabilityHttpOptions {
  incidentId: string;
  by?: string;
  note?: string;
}

export interface ServiceIncidentActivityOptions extends ServiceObservabilityHttpOptions {
  incidentId: string;
}

${Object.entries(constants)
  .map(([name]) => `export declare const ${name}: readonly string[];`)
  .join('\n')}

export declare function getServiceStatus(options: ServiceObservabilityHttpOptions): Promise<ServiceStatusResponse>;
/** Build the typed MCP call for the same shared Service Status projection. */
export declare function createServiceStatusMcpToolCall(options?: ServiceStatusMcpToolCallOptions): ServiceStatusMcpToolCall;
export declare function getServiceContracts(options: ServiceObservabilityHttpOptions): Promise<ServiceContractsResponse>;
export declare function getServiceBrowserCapabilityRegistry(options: ServiceObservabilityHttpOptions): Promise<ServiceBrowserCapabilityRegistryResponse>;
/** Evaluate browser capability launch gates without starting Chrome. */
export declare function getServiceBrowserCapabilityPreflight(options: ServiceBrowserCapabilityPreflightOptions): Promise<ServiceBrowserCapabilityPreflightResponse>;
/** Evaluate remote-view route readiness gates without launching Chrome. */
export declare function getServiceRemoteViewRoutePreflight(options: ServiceRemoteViewRoutePreflightOptions): Promise<ServiceRemoteViewRoutePreflightResponse>;
export declare function getServiceProfiles(options: ServiceQueryOptions): Promise<ServiceProfilesResponse>;
export declare function getServiceProfileAllocation(options: ServiceIdOptions): Promise<ServiceProfileAllocationResponse>;
/** Fetch the selected profile allocation advertised by an access-plan response. */
export declare function getServiceProfileAllocationForAccessPlan(options: ServiceAccessPlanProfileAllocationOptions): Promise<ServiceProfileAllocationResponse>;
/** Summarize browser ownership and readiness from one profile allocation row. */
export declare function summarizeServiceProfileAllocationBrowserHealth(allocation?: ServiceProfileAllocation | ServiceProfileAllocationResponse | null): ServiceProfileAllocationBrowserHealthSummary;
/** Read one profile's no-launch target readiness rows. */
export declare function getServiceProfileReadiness(options: ServiceIdOptions): Promise<ServiceProfileReadinessResponse>;
/** Read one profile's joined no-launch diagnosis and recourse projection. */
export declare function getServiceProfileDiagnosis(options: ServiceIdOptions): Promise<ServiceProfileDiagnosisResponse>;
/** Read the operator-ready detached profile seeding handoff for one profile. */
export declare function getServiceProfileSeedingHandoff(options: ServiceProfileSeedingHandoffOptions): Promise<ServiceProfileSeedingHandoffResponse>;
/** Persist lifecycle state for a CDP-free profile seeding handoff. */
export declare function updateServiceProfileSeedingHandoff(options: ServiceProfileSeedingHandoffUpdateOptions): Promise<ServiceProfileSeedingHandoffUpdateResponse>;
export declare function summarizeServiceProfileReadiness(readiness?: ServiceProfileReadinessResponse | null): ServiceProfileReadinessSummary;
export declare function findServiceProfileForIdentity(profiles: ServiceProfileRecord[] | undefined | null, options: ServiceProfileIdentityMatchOptions): ServiceProfileIdentityMatchResult;
/** Older descriptive alias for lookupServiceProfile. */
export declare function getServiceProfileForIdentity(options: ServiceProfileIdentityLookupOptions): Promise<ServiceProfileLookupResponse>;
/** Ask agent-browser to select a managed profile by service plus login, site, or target identity. */
export declare function lookupServiceProfile(options: ServiceProfileIdentityLookupOptions): Promise<ServiceProfileLookupResponse>;
/** Ask agent-browser for the no-launch profile, policy, provider, challenge, and readiness recommendation. */
export declare function getServiceAccessPlan(options: ServiceAccessPlanOptions): Promise<ServiceAccessPlanResponse>;
/** Summarize the no-launch browser-build routing explanation from an access plan. */
export declare function summarizeServiceAccessPlanBrowserBuildSelection(accessPlan?: ServiceAccessPlanResponse | null): ServiceAccessPlanBrowserBuildSelectionSummary;
/** Broker-first helper that access-plans, optionally registers a fallback profile, optionally adds a readiness monitor, and returns the refreshed recommendation. */
export declare function acquireServiceLoginProfile(options: ServiceProfileAcquisitionOptions): Promise<ServiceProfileAcquisitionResult>;
/** Build a compact broker-first profile acquisition summary for logs, traces, and operator-facing example output. */
export declare function summarizeServiceProfileAcquisition(profileAcquisition: ServiceProfileAcquisitionResult): ServiceProfileAcquisitionSummary;
export declare function getServiceBrowsers(options: ServiceQueryOptions): Promise<ServiceBrowsersResponse>;
export declare function getServiceDisplayAllocations(options: ServiceQueryOptions): Promise<ServiceDisplayAllocationsResponse>;
export declare function getServiceRemoteViewRoutes(options: ServiceQueryOptions): Promise<ServiceRemoteViewRoutesResponse>;
export declare function getServiceRoutePool(options: ServiceQueryOptions): Promise<ServiceRoutePoolResponse>;
export declare function getServiceViewerLeases(options: ServiceQueryOptions): Promise<ServiceViewerLeasesResponse>;
export declare function getServiceProfileLeases(options: ServiceQueryOptions): Promise<ServiceProfileLeasesResponse>;
export declare function watchServiceProfileLeases(options: ServiceProfileLeaseWatchOptions): AsyncGenerator<ServiceProfileLeasesResponse, void, void>;
export declare function getServiceProfileLease(options: ServiceProfileLeaseDetailOptions): Promise<ServiceProfileLeaseDetailResponse>;
export declare function explainServiceProfileLease(options: ServiceProfileLeaseDetailOptions): Promise<ServiceProfileLeaseExplainResponse>;
export declare function doctorServiceProfileLeases(options: ServiceQueryOptions): Promise<ServiceProfileLeaseDoctorResponse>;
export declare function rejoinServiceProfileLease(options: ServiceProfileLeaseMutationOptions): Promise<ServiceProfileLeaseMutationResponse>;
export declare function renewServiceProfileLease(options: ServiceProfileLeaseRenewOptions): Promise<ServiceProfileLeaseMutationResponse>;
export declare function releaseServiceProfileLease(options: ServiceProfileLeaseMutationOptions): Promise<ServiceProfileLeaseMutationResponse>;
export declare function planServiceProfileLeaseReconciliation(options: ServiceProfileLeaseReconcilePlanOptions): Promise<ServiceProfileLeaseReconcilePlanResponse>;
export declare function applyServiceProfileLeaseReconciliation(options: ServiceProfileLeaseReconcileApplyOptions): Promise<ServiceProfileLeaseReconcileApplyResponse>;
export declare function planServiceProfileLeaseRecovery(options: ServiceProfileLeaseRecoveryPlanOptions): Promise<ServiceProfileLeaseRecoveryPlanResponse>;
export declare function applyServiceProfileLeaseRecovery(options: ServiceProfileLeaseRecoveryApplyOptions): Promise<ServiceProfileLeaseRecoveryApplyResponse>;
export declare function planServiceProfileRecovery(options: ServiceProfileRecoveryPlanOptions): Promise<ServiceProfileRecoveryPlanResponse>;
export declare function planServiceProfileRepair(options: ServiceProfileRepairPlanOptions): Promise<ServiceProfileRecoveryPlanResponse>;
export declare function applyServiceProfileRepair(options: ServiceProfileRepairApplyOptions): Promise<ServiceProfileRecoveryApplyResponse>;
export declare function planServiceProfileReset(options: ServiceProfileResetPlanOptions): Promise<ServiceProfileResetPlanResponse>;
export declare function applyServiceProfileReset(options: ServiceProfileResetApplyOptions): Promise<ServiceProfileResetApplyResponse>;
export declare function acquireServiceProfile(options: ServiceProfileAcquireOptions): Promise<ServiceProfileAcquireResponse>;
export declare function applyServiceProfileRecovery(options: ServiceProfileRecoveryApplyOptions): Promise<ServiceProfileRecoveryApplyResponse>;
export declare function getServiceProfileRecoveryStatus(options: ServiceProfileRecoveryStatusOptions): Promise<ServiceProfileRecoveryStatusResponse>;
export declare function findServiceDisplayAllocation(records: ServiceDisplayAllocationRecord[] | ServiceDisplayAllocationsResponse | null | undefined, id: string): ServiceDisplayAllocationRecord | null;
export declare function findServiceRemoteViewRoute(records: ServiceRemoteViewRouteRecord[] | ServiceRemoteViewRoutesResponse | null | undefined, id: string): ServiceRemoteViewRouteRecord | null;
export declare function findServiceViewerLease(records: ServiceViewerLeaseRecord[] | ServiceViewerLeasesResponse | null | undefined, id: string): ServiceViewerLeaseRecord | null;
export declare function findServiceProfileLease(records: ServiceProfileLeaseRecord[] | ServiceProfileLeasesResponse | null | undefined, id: string): ServiceProfileLeaseRecord | null;
export declare function getServiceSessions(options: ServiceQueryOptions): Promise<ServiceSessionsResponse>;
export declare function getServiceTabs(options: ServiceQueryOptions): Promise<ServiceTabsResponse>;
export declare function getServiceMonitors(options: ServiceMonitorQueryOptions): Promise<ServiceMonitorsResponse>;
/** Ask the service to run due active monitor checks immediately. */
export declare function runDueServiceMonitors(options: ServiceObservabilityHttpOptions): Promise<ServiceMonitorRunDueResponse>;
/** Summarize monitor run results for the target identities advertised by an access plan. */
export declare function summarizeServiceAccessPlanMonitorRunDue(options: {
  accessPlan: ServiceAccessPlanResponse;
  monitorRunDue: ServiceMonitorRunDueResponse;
}): ServiceAccessPlanMonitorRunDueSummary;
/** Summarize UI-neutral trace-context attention rows for software clients. */
export declare function summarizeServiceTraceAttention(trace?: ServiceTraceResponse | null): ServiceTraceAttentionSummary;
/** Summarize retained trace display-allocation intent for software clients. */
export declare function summarizeServiceTraceDisplayAllocations(trace?: ServiceTraceResponse | null): ServiceTraceDisplayAllocationClientSummary;
/** Build copyable CLI, HTTP, and MCP trace references for one filter set. */
export declare function createServiceTraceHandoff(options?: ServiceTraceHandoffOptions): ServiceTraceHandoffSummary;
/** Build copyable CLI, HTTP, and MCP incident references for one filter set. */
export declare function createServiceIncidentHandoff(options?: ServiceIncidentHandoffOptions): ServiceIncidentHandoffSummary;
export declare function getServiceSitePolicies(options: ServiceQueryOptions): Promise<ServiceSitePoliciesResponse>;
export declare function getServiceProviders(options: ServiceQueryOptions): Promise<ServiceProvidersResponse>;
export declare function getServiceChallenges(options: ServiceQueryOptions): Promise<ServiceChallengesResponse>;
export declare function postServiceReconcile(options: ServiceObservabilityHttpOptions): Promise<ServiceReconcileResponse>;
export declare function upsertServiceProfile(options: ServiceProfileMutationOptions): Promise<ServiceProfileUpsertResponse>;
export declare function registerServiceLoginProfile(options: ServiceLoginProfileRegistrationOptions): Promise<ServiceProfileUpsertResponse>;
export declare function registerExternalProfile(options: ServiceExternalProfileRegistrationOptions): Promise<ServiceProfileUpsertResponse>;
/** Build the standard no-launch profile-readiness monitor record for one target identity. */
export declare function createServiceProfileReadinessMonitor(options: ServiceProfileReadinessMonitorRecipeOptions): { id: string, monitor: Record<string, unknown> };
/** Upsert the standard no-launch profile-readiness monitor for one target identity. */
export declare function upsertServiceProfileReadinessMonitor(options: ServiceProfileReadinessMonitorOptions): Promise<ServiceMonitorUpsertResponse>;
/** Ask the service to merge bounded-probe freshness evidence into a profile. */
export declare function updateServiceProfileFreshness(options: ServiceProfileFreshnessUpdateOptions): Promise<ServiceProfileUpsertResponse>;
/** Record the result of a bounded post-close seeding auth probe. */
export declare function verifyServiceProfileSeeding(options: ServiceProfileFreshnessUpdateOptions): Promise<ServiceProfileUpsertResponse>;
/** Run the post-close seeding verification recipe advertised by an access plan. */
export declare function runServiceAccessPlanPostSeedingProbe(options: ServiceAccessPlanPostSeedingProbeRunOptions): Promise<ServiceAccessPlanPostSeedingProbeRunResult>;
/** Run the due-monitor recipe advertised by an access plan. */
export declare function runServiceAccessPlanMonitorRunDue(options: ServiceAccessPlanMonitorRunDueOptions): Promise<ServiceMonitorRunDueResponse>;
/** Run the browser-capability preflight recipe advertised by an access plan. */
export declare function runServiceAccessPlanBrowserCapabilityPreflight(options: ServiceAccessPlanBrowserCapabilityPreflightRunOptions): Promise<ServiceBrowserCapabilityPreflightResponse>;
export declare function deleteServiceProfile(options: ServiceIdOptions): Promise<ServiceProfileDeleteResponse>;
export declare function upsertServiceSession(options: ServiceSessionMutationOptions): Promise<ServiceSessionUpsertResponse>;
export declare function deleteServiceSession(options: ServiceIdOptions): Promise<ServiceSessionDeleteResponse>;
export declare function upsertServiceSitePolicy(options: ServiceSitePolicyMutationOptions): Promise<ServiceSitePolicyUpsertResponse>;
export declare function deleteServiceSitePolicy(options: ServiceIdOptions): Promise<ServiceSitePolicyDeleteResponse>;
export declare function upsertServiceMonitor(options: ServiceMonitorMutationOptions): Promise<ServiceMonitorUpsertResponse>;
export declare function deleteServiceMonitor(options: ServiceIdOptions): Promise<ServiceMonitorDeleteResponse>;
export declare function pauseServiceMonitor(options: ServiceIdOptions): Promise<ServiceMonitorStateResponse>;
export declare function resumeServiceMonitor(options: ServiceIdOptions): Promise<ServiceMonitorStateResponse>;
export declare function resetServiceMonitorFailures(options: ServiceIdOptions): Promise<ServiceMonitorStateResponse>;
export declare function triageServiceMonitor(options: ServiceMonitorTriageOptions): Promise<ServiceMonitorTriageResponse>;
export declare function upsertServiceProvider(options: ServiceProviderMutationOptions): Promise<ServiceProviderUpsertResponse>;
export declare function deleteServiceProvider(options: ServiceIdOptions): Promise<ServiceProviderDeleteResponse>;
export declare function upsertServiceBrowserCapabilityRegistryRecord(options: ServiceBrowserCapabilityRegistryUpsertOptions): Promise<ServiceBrowserCapabilityRegistryUpsertResponse>;
export declare function upsertServiceBrowserPreferenceBinding(options: ServiceBrowserPreferenceBindingOptions): Promise<ServiceBrowserCapabilityRegistryUpsertResponse>;
export declare function summarizeServiceBrowserPreferenceCommands(registry: ServiceBrowserCapabilityRegistryResponse | Record<string, unknown>, options?: ServiceBrowserPreferenceCommandOptions): ServiceBrowserPreferenceCommandSummary;
export declare function cancelServiceJob(options: ServiceJobCancelOptions): Promise<ServiceJobCancelResponse>;
export declare function retryServiceBrowser(options: ServiceBrowserRetryOptions): Promise<ServiceBrowserRetryResponse>;
export declare function applyServiceRemedies(options: ServiceRemediesApplyOptions): Promise<ServiceRemediesApplyResponse>;
export declare function acknowledgeServiceIncident(options: ServiceIncidentMutationOptions): Promise<ServiceIncidentAcknowledgeResponse>;
export declare function resolveServiceIncident(options: ServiceIncidentMutationOptions): Promise<ServiceIncidentResolveResponse>;
export declare function getServiceJobs(options: ServiceQueryOptions): Promise<ServiceJobsResponse>;
export declare function getServiceJob(options: ServiceIdOptions): Promise<ServiceJobsResponse>;
export declare function getServiceEvents(options: ServiceQueryOptions): Promise<ServiceEventsResponse>;
export declare function getServiceIncidents(options: ServiceQueryOptions): Promise<ServiceIncidentsResponse>;
export declare function getServiceIncident(options: ServiceIdOptions): Promise<ServiceIncidentsResponse>;
export declare function getServiceIncidentActivity(options: ServiceIncidentActivityOptions): Promise<ServiceIncidentActivityResponse>;
export declare function getServiceTrace(options: ServiceQueryOptions): Promise<ServiceTraceResponse>;
`;
}

function stringUnionType(name, values) {
  return `export type ${name} =\n${values.map((value) => `  | ${JSON.stringify(value)}`).join('\n')};\n`;
}

function generatedHeader() {
  return `// Generated by scripts/generate-service-observability-client.js from docs/dev/contracts/service-*.json.
// Do not edit by hand.

`;
}
