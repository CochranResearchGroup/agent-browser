import { mergeCatalogLayers } from "../../../../skills/agent-browser/scripts/family-catalog-core.mjs";
import { describeCapability, discover } from "../../../../skills/agent-browser/scripts/discover-family-core.mjs";
import { selectIdentity, validDiscovery, validatePreferences } from "../../../../skills/agent-browser/scripts/route-identity-core.mjs";
import { choose, validAssessment } from "../../../../skills/agent-browser/scripts/choose-method-core.mjs";
import { evaluateReadiness } from "../../../../skills/agent-browser/scripts/family-readiness-core.mjs";
import { evaluateMaintenance, validateMaintenanceSchedule } from "../../../../skills/agent-browser/scripts/family-maintenance-core.mjs";

type Scope = "local" | "synthetic";
type CatalogLink = { id: string; name: string; ref: string };
type Application = CatalogLink & { aliases: string[]; familyIds: string[] };
type Capability = CatalogLink & {
  applicationId: string;
  aliases: string[];
  constraints: string[];
  identityIds: string[];
  methodIds: string[];
  guideIds: string[];
};
type Identity = { id: string; label: string; ref: string; profileRef?: string };
type Readiness = { identityId: string; methodId: string; state: string; ref: string };
type Method = { id: string; kind: string; constraints: string[]; ref: string };

export type Catalog = {
  scope: Scope;
  applications: Application[];
  capabilities: Capability[];
  families: CatalogLink[];
};
export type Match = {
  status: "matched";
  evidenceScope: Scope;
  application: CatalogLink;
  capability: CatalogLink;
  families: CatalogLink[];
  identities: Identity[];
  methods: Method[];
  constraints: string[];
  guides: CatalogLink[];
  readiness: Readiness[];
  nextAction: string;
};
type SearchResult = Match | {
  status: "no_match" | "ambiguous_application" | "ambiguous_capability";
  applications?: CatalogLink[];
  capabilities?: CatalogLink[];
  nextAction: string;
};
export type Preferences = {
  schemaVersion: 1;
  scope: Scope;
  applications: {
    applicationId: string;
    preferredIdentityId?: string;
    aliases?: { name: string; identityId: string }[] | null;
    projects?: { projectId: string; identityId: string }[] | null;
  }[];
};
export type CoverageRow = Readiness & {
  applicationId: string;
  capabilityId: string;
  profileRef: string | null;
  workspaceRef: string;
  revision: string;
  dependencies: Record<string, string>;
  reason: string;
  evidenceKind?: string;
  acceptanceRef?: string;
  historicalRef?: string;
  limitationCodes?: string[];
};
export type Coverage = {
  asOf: { earliestUtc: string; latestUtc: string };
  coverage: CoverageRow[];
};
type MethodRanking = {
  status: "selected" | "no_eligible_method" | "ambiguous_method";
  nextAction: string;
  selectedMethodId?: string;
  selectionReason?: { criterion: string };
  ranked: { methodId: string; assessmentRef?: string }[];
  excluded: { methodId: string; reasons: string[] }[];
};
type IdentitySelection = {
  status: "invalid_request" | "selected" | "ambiguous_identity" | "identity_unavailable";
  identity?: { id: string; profileRef?: string };
  candidateIds?: string[];
  source?: string;
  nextAction: string;
};

export function parseCatalog(layers: unknown[]) {
  if (!layers.length) throw new Error("missing catalog");
  const [base, ...extensions] = layers;
  return mergeCatalogLayers([base, ...extensions]) as Catalog;
}

export function searchCatalog(catalog: Catalog, request: string) {
  return discover(catalog, request) as SearchResult;
}

export function describeSelection(catalog: Catalog, application: Application, capability: Capability) {
  return describeCapability(catalog, application, capability) as Match;
}

export function parsePreferences(value: unknown, scope: Scope): Preferences {
  const settings = validatePreferences(value, scope) as Preferences;
  return {
    schemaVersion: 1,
    scope,
    applications: settings.applications.map(({ applicationId, preferredIdentityId, aliases, projects }) => ({
      applicationId,
      ...(preferredIdentityId === undefined ? {} : { preferredIdentityId }),
      ...(aliases ? { aliases: aliases.map(({ name, identityId }) => ({ name, identityId })) } : {}),
      ...(projects ? { projects: projects.map(({ projectId, identityId }) => ({ projectId, identityId })) } : {}),
    })),
  };
}

export function emptyPreferences(scope: Scope): Preferences {
  return { schemaVersion: 1, scope, applications: [] };
}

export function currentPreference(settings: Preferences, applicationId: string) {
  return settings.applications.find((entry) => entry.applicationId === applicationId);
}

export function setPreferredIdentity(settings: Preferences, applicationId: string, identityId: string): Preferences {
  const entry = { ...currentPreference(settings, applicationId), applicationId };
  if (identityId) entry.preferredIdentityId = identityId;
  else delete entry.preferredIdentityId;
  return {
    ...settings,
    applications: [...settings.applications.filter((item) => item.applicationId !== applicationId), entry],
  };
}

export function resolveIdentity(discovery: Match, settings: Preferences, explicit: string, project: string): IdentitySelection {
  if (!validDiscovery(discovery)) {
    return { status: "invalid_request", nextAction: "review_discovery_and_request" };
  }
  const request = { discovery, explicit: explicit.trim() ? explicit : undefined, project: project.trim() ? project : undefined };
  return selectIdentity(request, currentPreference(settings, discovery.application.id) ?? {}) as IdentitySelection;
}

export function assessMethods(input: unknown, discovery: Match, identityId: string) {
  if (!validAssessment(input, discovery, identityId)) return null;
  return choose(discovery, identityId, input) as MethodRanking;
}

export function projectCoverage(input: unknown, scope: Scope) {
  if (!input || typeof input !== "object" || !("evidenceScope" in input) || input.evidenceScope !== scope) {
    throw new Error("scope mismatch");
  }
  return evaluateReadiness(input) as Coverage;
}

type CheckScope = Pick<CoverageRow, "applicationId" | "capabilityId" | "identityId" | "methodId" |
  "profileRef" | "workspaceRef">;
type Check = { id: string; kind: string; scope: CheckScope };
type MaintenanceReport = {
  evidenceScope: Scope;
  checks: { id: string; status: string; state?: string; reason?: string; limitationCount?: number }[];
  backlog: { owner: string; failureKind: string; checkIds: string[]; failures: number; nextAction: string }[];
};

function checkScopeKey(scope: CheckScope) {
  return JSON.stringify([scope.applicationId, scope.capabilityId, scope.identityId, scope.methodId,
    scope.profileRef, scope.workspaceRef]);
}

/** Join findings only to the exact coverage projection admitted by the shared maintenance core. */
export function projectMaintenance(input: unknown, scope: Scope) {
  const packet = input as { readiness?: { evidenceScope?: unknown }; checks: Check[] } | null;
  if (packet?.readiness?.evidenceScope !== scope) throw new Error("scope mismatch");
  const evidence = new Map<string, CoverageRow>();
  const report = evaluateMaintenance(input, (readiness: unknown) => {
    const coverage = evaluateReadiness(readiness);
    for (const row of coverage.coverage as CoverageRow[]) evidence.set(checkScopeKey(row), row);
    return coverage;
  }) as MaintenanceReport;
  return {
    report,
    passiveCheckIds: packet.checks.filter(check => check.kind === "passive").map(check => check.id),
    evidence: new Map(packet.checks.map(check => [check.id, evidence.get(checkScopeKey(check.scope))])),
  };
}

export type Maintenance = ReturnType<typeof projectMaintenance>;
export type MaintenanceSchedule = { enabled: boolean; intervalMinutes: number; checkIds: string[] };
export type ScheduleReadback = {
  revision: number;
  schedule: MaintenanceSchedule;
};

export function parseScheduleReadback(input: unknown): ScheduleReadback {
  const record = input as { schemaVersion?: number; revision?: number; schedule?: unknown; status?: string } | null;
  if (record?.schemaVersion !== 1 || record.status !== "configured_only" ||
    typeof record.revision !== "number" || !Number.isSafeInteger(record.revision) || record.revision < 0) {
    throw new Error("invalid schedule readback");
  }
  return { revision: record.revision, schedule: validateMaintenanceSchedule(record.schedule) };
}

export function createScheduleUpdate(current: ScheduleReadback, draft: MaintenanceSchedule) {
  if (current.revision === Number.MAX_SAFE_INTEGER) throw new Error("schedule revision exhausted");
  return { expectedRevision: current.revision, schedule: validateMaintenanceSchedule(draft) };
}
