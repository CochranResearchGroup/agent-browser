"use client";

import { useState, type ChangeEvent, type FormEvent } from "react";
import { AutomationFamiliesMaintenance } from "@/components/automation-families-maintenance";
import {
  assessMethods, currentPreference, describeSelection, emptyPreferences, parseCatalog, parsePreferences,
  parseScheduleReadback, projectCoverage, projectMaintenance, resolveIdentity, searchCatalog, setPreferredIdentity,
  type Catalog, type Coverage, type CoverageRow, type Maintenance, type Match, type Preferences, type ScheduleReadback,
} from "@/lib/automation-families";

type DocumentKind = "catalog" | "preferences" | "readiness" | "assessment" | "maintenance" | "currentSchedule" | "earlierSchedule";
type Documents = {
  catalog: Catalog;
  preferences: Preferences;
  coverage?: Coverage;
  assessment?: unknown;
  maintenance?: Maintenance;
  currentSchedule?: ScheduleReadback;
  earlierSchedule?: ScheduleReadback;
};
type LocalPreferenceFile = {
  createWritable(): Promise<{
    write(text: string): Promise<void>;
    close(): Promise<void>;
    abort?(): Promise<void>;
  }>;
  getFile(): Promise<File>;
};
type FilePicker = Window & {
  showSaveFilePicker?: (options: {
    suggestedName: string;
    types: { description: string; accept: Record<string, string[]> }[];
  }) => Promise<LocalPreferenceFile>;
};

const fileLabels = {
  catalog: "Catalog files",
  preferences: "Preference file",
  readiness: "Readiness packet",
  assessment: "Method assessment",
};
const noticeLabels = {
  catalog: "Catalog",
  preferences: "Preferences",
  readiness: "Readiness packet",
  assessment: "Method assessment",
  maintenance: "Maintenance packet",
  currentSchedule: "Current schedule readback",
  earlierSchedule: "Earlier schedule readback",
};
const preferenceFilename = "family-preferences.json";
const preferenceText = (settings: Preferences) => JSON.stringify(settings, null, 2) + "\n";

async function readJson(file: File) {
  return JSON.parse(await file.text()) as unknown;
}

/** Keep operator-selected files in this page's memory. Only an explicit save or
 * download writes preferences, in the same format the skill router reads. */
export function useAutomationFamilyDocuments() {
  const [documents, setDocuments] = useState<Documents>();
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  async function importDocuments(kind: DocumentKind, event: ChangeEvent<HTMLInputElement>) {
    const files = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = "";
    if (!files.length) return;
    setBusy(true);
    setNotice("");
    setError("");
    try {
      if (kind === "catalog") {
        const catalog = parseCatalog(await Promise.all(files.map(readJson)));
        setDocuments({ catalog, preferences: emptyPreferences(catalog.scope) });
      } else if (documents) {
        const input = await readJson(files[0]);
        const scope = documents.catalog.scope;
        if (kind === "preferences") {
          setDocuments({ ...documents, preferences: parsePreferences(input, scope) });
        } else if (kind === "readiness") {
          setDocuments({ ...documents, coverage: projectCoverage(input, scope) });
        } else if (kind === "maintenance") {
          setDocuments({ ...documents, maintenance: projectMaintenance(input, scope) });
        } else if (kind === "currentSchedule") {
          const currentSchedule = parseScheduleReadback(input);
          setDocuments({ ...documents, currentSchedule, earlierSchedule: undefined });
        } else if (kind === "earlierSchedule") {
          const earlierSchedule = parseScheduleReadback(input);
          if (!documents.currentSchedule || earlierSchedule.revision >= documents.currentSchedule.revision) {
            throw new Error("earlier schedule revision required");
          }
          setDocuments({ ...documents, earlierSchedule });
        } else {
          if (!input || typeof input !== "object" || !("evidenceScope" in input) || input.evidenceScope !== scope) {
            throw new Error("scope mismatch");
          }
          setDocuments({ ...documents, assessment: input });
        }
      }
      setNotice(`${noticeLabels[kind]} opened.`);
    } catch {
      setError(`${noticeLabels[kind]} could not be imported. Check the schema, scope and references.`);
    } finally {
      setBusy(false);
    }
  }

  function changePreference(applicationId: string, identityId: string) {
    if (!documents) return;
    setDocuments({ ...documents, preferences: setPreferredIdentity(documents.preferences, applicationId, identityId) });
    setNotice("Preference changed for this page. Save or download it to use it again later.");
    setError("");
  }

  async function savePreferences() {
    if (!documents) return;
    const picker = window as FilePicker;
    if (!picker.showSaveFilePicker) {
      setError("Direct file save is unavailable in this browser. Download preferences instead.");
      return;
    }
    setBusy(true);
    setNotice("");
    setError("");
    const contents = preferenceText(documents.preferences);
    try {
      const file = await picker.showSaveFilePicker({
        suggestedName: preferenceFilename,
        types: [{ description: "Automation family preferences", accept: { "application/json": [".json"] } }],
      });
      const writer = await file.createWritable();
      try {
        await writer.write(contents);
        await writer.close();
      } catch (writeError) {
        await writer.abort?.().catch(() => {});
        throw writeError;
      }
      if (await (await file.getFile()).text() !== contents) {
        setError("The saved preferences could not be confirmed. Reopen the file to check it.");
        return;
      }
      setNotice("Preferences saved and read back.");
    } catch (saveError) {
      if (!(saveError instanceof DOMException && saveError.name === "AbortError")) {
        setError("The saved preferences could not be confirmed. Check file access or download preferences.");
      }
    } finally {
      setBusy(false);
    }
  }

  function downloadPreferences() {
    if (!documents) return;
    const url = URL.createObjectURL(new Blob([preferenceText(documents.preferences)], { type: "application/json" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = preferenceFilename;
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
    setError("");
    setNotice("Preferences download requested. Open the downloaded file to restore them.");
  }

  return { documents, busy, notice, error, importDocuments, changePreference, savePreferences, downloadPreferences };
}

/** The dashboard presents owner-supplied discovery and coverage locally. */
export function AutomationFamiliesLibrary({ source }: { source: ReturnType<typeof useAutomationFamilyDocuments> }) {
  const { documents, busy, notice, error, importDocuments } = source;
  return (
    <section aria-label="Automation Families">
      <label>{fileLabels.catalog}
        <input type="file" accept=".json,application/json" multiple disabled={busy}
          onChange={event => void importDocuments("catalog", event)} />
      </label>
      <p>Select an agent catalog and any same-scope extensions together.</p>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {documents ? (
        <>
          <p>{documents.catalog.scope === "synthetic" ? "Synthetic fixture" : "Local catalog"}.
            Workspace access must be verified by the application.</p>
          <CatalogInspection key={documents.catalog.scope} source={source} documents={documents} />
        </>
      ) : <p>Open a family catalog to inspect its routes.</p>}
    </section>
  );
}

function CatalogInspection({ source, documents }: {
  source: ReturnType<typeof useAutomationFamilyDocuments>;
  documents: Documents;
}) {
  const { catalog, preferences, assessment, coverage } = documents;
  const [applicationId, setApplicationId] = useState("");
  const [capabilityId, setCapabilityId] = useState("");
  const [request, setRequest] = useState("");
  const [submitted, setSubmitted] = useState("");
  const match = submitted ? searchCatalog(catalog, submitted) : null;
  const displayedApplicationId = match?.status === "matched" ? match.application.id : applicationId;
  const displayedCapabilityId = match?.status === "matched" ? match.capability.id : capabilityId;
  const application = catalog.applications.find(({ id }) => id === displayedApplicationId) ??
    (catalog.applications.length === 1 ? catalog.applications[0] : undefined);
  const capabilities = catalog.capabilities.filter(item => item.applicationId === application?.id);
  const capability = capabilities.find(({ id }) => id === displayedCapabilityId) ??
    (capabilities.length === 1 ? capabilities[0] : undefined);
  const description = match ? match.status === "matched" ? match : undefined :
    application && capability ? describeSelection(catalog, application, capability) : undefined;

  function search(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setSubmitted(request.trim());
  }

  return (
    <>
      <details>
        <summary>Catalog relationships</summary>
        <ul className="grid gap-2">
          {catalog.families.map(family => (
            <li key={family.id}>{family.name} <code>{family.ref}</code>
              <div>{catalog.applications.filter(item => item.familyIds.includes(family.id))
                .map(item => item.name).join(", ") || "No application listed"}</div>
            </li>
          ))}
        </ul>
      </details>
      <form onSubmit={search}>
        <label>Describe a task
          <input value={request} onChange={event => setRequest(event.target.value)} />
        </label>
        <button type="submit" disabled={!request.trim()}>Discover routes</button>
      </form>
      <label>Application
        <select value={application?.id ?? ""} onChange={event => {
          setApplicationId(event.target.value);
          setCapabilityId("");
          setSubmitted("");
        }}>
          <option value="">Choose an application</option>
          {catalog.applications.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
        </select>
      </label>
      <label>Capability
        <select value={capability?.id ?? ""} disabled={!application} onChange={event => {
          setCapabilityId(event.target.value);
          setSubmitted("");
        }}>
          <option value="">Choose a capability</option>
          {capabilities.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
        </select>
      </label>
      {match && !description && match.status !== "matched" && (
        <p><code>{match.status}</code>. {[...(match.applications ?? []), ...(match.capabilities ?? [])]
          .map(item => item.name).join(", ")} <code>{match.nextAction}</code></p>
      )}
      {description && <RouteInspection key={description.capability.id} match={description}
        preferences={preferences} assessment={assessment} coverage={coverage} source={source} />}
      <AutomationFamiliesMaintenance maintenance={documents.maintenance} current={documents.currentSchedule}
        earlier={documents.earlierSchedule} busy={source.busy} importDocuments={source.importDocuments} />
      <details>
        <summary>Private evidence and preferences</summary>
        {(["preferences", "readiness", "assessment"] as const).map(kind => (
          <label key={kind}>{fileLabels[kind]}
            <input type="file" accept=".json,application/json" disabled={source.busy}
              onChange={event => void source.importDocuments(kind, event)} />
          </label>
        ))}
        <div className="flex flex-wrap gap-2">
          <button type="button" disabled={source.busy} onClick={() => void source.savePreferences()}>Save preferences to file</button>
          <button type="button" disabled={source.busy} onClick={source.downloadPreferences}>Download preferences</button>
        </div>
      </details>
    </>
  );
}

function RouteInspection({ match, preferences, assessment, coverage, source }: {
  match: Match;
  preferences: Preferences;
  assessment: unknown;
  coverage?: Coverage;
  source: ReturnType<typeof useAutomationFamilyDocuments>;
}) {
  const [explicit, setExplicit] = useState("");
  const [project, setProject] = useState("");
  const preference = currentPreference(preferences, match.application.id);
  const preferred = preference?.preferredIdentityId ?? "";
  const chosen = resolveIdentity(match, preferences, explicit, project);
  const ranking = assessment !== undefined && chosen.status === "selected" && chosen.identity
    ? assessMethods(assessment, match, chosen.identity.id) : undefined;
  const rows = coverage?.coverage.filter(row => row.applicationId === match.application.id &&
    row.capabilityId === match.capability.id && match.identities.some(identity => identity.id === row.identityId) &&
    match.methods.some(method => method.id === row.methodId));
  return (
    <article>
      <h3>{match.application.name} · {match.capability.name}</h3>
      <dl className="grid gap-2">
        <div><dt>Families</dt><dd>{match.families.map(family => <div key={family.id}>
          <span>{family.name}</span> <code>{family.ref}</code>
        </div>)}</dd></div>
        <div><dt>References</dt><dd><code>{match.application.ref}</code><br /><code>{match.capability.ref}</code></dd></div>
        <div><dt>Guides</dt><dd>{match.guides.length ? match.guides.map(guide =>
          <div key={guide.id}>{guide.name} <code>{guide.ref}</code></div>) : "No guide listed."}</dd></div>
        {match.constraints.length > 0 && <div><dt>Constraints</dt>
          <dd>{match.constraints.map(constraint => <div key={constraint}>{constraint}</div>)}</dd>
        </div>}
      </dl>
      <fieldset>
        <legend>Workspace routing</legend>
        <ul className="grid gap-2">{match.identities.map(identity => (
          <li key={identity.id}>{identity.label} <code>{identity.ref}</code>
            <div>{identity.profileRef ? <code>{identity.profileRef}</code> : "No profile binding"}</div>
          </li>
        ))}</ul>
        <label>Preferred identity
          <select value={preferred} disabled={source.busy}
            onChange={event => source.changePreference(match.application.id, event.target.value)}>
            <option value="">No preference</option>
            {preferred && !match.identities.some(({ id }) => id === preferred) &&
              <option value={preferred}>Unavailable for this capability ({preferred})</option>}
            {match.identities.map(identity => <option key={identity.id} value={identity.id}>{identity.label}</option>)}
          </select>
        </label>
        {(preference?.aliases?.length || preference?.projects?.length) ? <details>
          <summary>Application aliases and project bindings</summary>
          <ul>
            {preference?.aliases?.map(({ name, identityId }, index) => <li key={index}>Alias {name} → {identityId}</li>)}
            {preference?.projects?.map(({ projectId, identityId }) => <li key={projectId}>Project {projectId} → {identityId}</li>)}
          </ul>
        </details> : null}
        <label>Explicit identity <input value={explicit} onChange={event => setExplicit(event.target.value)} /></label>
        <label>Project ID <input value={project} onChange={event => setProject(event.target.value)} /></label>
        <p aria-live="polite"><code>{chosen.status}</code>
          {chosen.source && <> · {chosen.source}</>}
          {chosen.identity && <> · {chosen.identity.id}</>}
          {chosen.candidateIds && <> · {chosen.candidateIds.join(", ")}</>}
          {" · "}<code>{chosen.nextAction}</code>
        </p>
      </fieldset>
      <fieldset>
        <legend>Methods and coverage</legend>
        {match.methods.length === 0 && <p>No method listed.</p>}
        {match.methods.map(method => (
          <div key={method.id}>
            {method.kind} <code>{method.ref}</code>
            <ul>{method.constraints.map(constraint => <li key={constraint}>{constraint}</li>)}</ul>
            {match.readiness.filter(entry => entry.methodId === method.id).map(entry =>
              <div key={entry.identityId}>Catalog · {entry.identityId} · {entry.state} · <code>{entry.ref}</code></div>)}
          </div>
        ))}
        {ranking && (
          <div aria-live="polite">
            <p><code>{ranking.status}</code> · <code>{ranking.nextAction}</code></p>
            {ranking.selectionReason && <p>Deciding criterion · {ranking.selectionReason.criterion}</p>}
            {ranking.ranked.map(method => <div key={method.methodId}>
              {method.methodId} · Eligible {method.methodId === ranking.selectedMethodId && "· Selected"}
              {method.assessmentRef && <> · <code>{method.assessmentRef}</code></>}
            </div>)}
            {ranking.excluded.map(method => <div key={method.methodId}>
              {method.methodId} · {method.reasons?.join(", ")}
            </div>)}
          </div>
        )}
        {ranking === null && <p>Method assessment does not match this route.</p>}
        {!assessment && <p>Open a method assessment to evaluate route eligibility.</p>}
        {coverage && <>
          <p>Coverage as of {coverage.asOf.earliestUtc} to {coverage.asOf.latestUtc}.</p>
          {!rows?.length && <p>No coverage for this capability in the packet.</p>}
          {rows?.map(row => <CoverageEntry
            key={JSON.stringify([row.identityId, row.methodId, row.profileRef, row.workspaceRef])} row={row} />)}
        </>}
      </fieldset>
    </article>
  );
}

function CoverageEntry({ row }: { row: CoverageRow }) {
  return (
    <details>
      <summary>{row.identityId} · {row.methodId} · {row.state}</summary>
      <dl className="grid gap-2">
        <div><dt>Evidence</dt><dd><code>{row.ref}</code> · {row.reason}</dd></div>
        <div><dt>Workspace</dt><dd><code>{row.workspaceRef}</code></dd></div>
        <div><dt>Profile</dt><dd>{row.profileRef ? <code>{row.profileRef}</code> : "None for this method"}</dd></div>
        <div><dt>Revision</dt><dd><code>{row.revision}</code></dd></div>
        <div><dt>Dependencies</dt><dd>{Object.entries(row.dependencies).map(([name, revision]) =>
          <div key={name}>{name} · <code>{revision}</code></div>)}</dd></div>
        {row.evidenceKind && <div><dt>Evidence kind</dt><dd>{row.evidenceKind}</dd></div>}
        {row.acceptanceRef && <div><dt>Independent acceptance</dt><dd><code>{row.acceptanceRef}</code></dd></div>}
        {row.historicalRef && <div><dt>Earlier evidence</dt><dd><code>{row.historicalRef}</code></dd></div>}
        {!!row.limitationCodes?.length && <div><dt>Limitations</dt><dd>{row.limitationCodes.join(", ")}</dd></div>}
      </dl>
    </details>
  );
}
