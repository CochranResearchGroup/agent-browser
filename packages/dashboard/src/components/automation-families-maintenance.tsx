"use client";

import { useState, type ChangeEvent, type FormEvent } from "react";
import {
  createScheduleUpdate, type Maintenance, type MaintenanceSchedule, type ScheduleReadback,
} from "@/lib/automation-families";

type MaintenanceDocument = "maintenance" | "currentSchedule" | "earlierSchedule";

export function AutomationFamiliesMaintenance({ maintenance, current, earlier, busy, importDocuments }: {
  maintenance?: Maintenance;
  current?: ScheduleReadback;
  earlier?: ScheduleReadback;
  busy: boolean;
  importDocuments: (kind: MaintenanceDocument, event: ChangeEvent<HTMLInputElement>) => Promise<void>;
}) {
  const labels = {
    maintenance: "Maintenance packet",
    currentSchedule: "Current schedule readback",
    earlierSchedule: "Earlier schedule readback",
  };
  return (
    <details>
      <summary>Maintenance</summary>
      <label>{labels.maintenance}
        <input type="file" accept=".json,application/json" disabled={busy}
          onChange={event => void importDocuments("maintenance", event)} />
      </label>
      {maintenance && <MaintenanceFindings maintenance={maintenance} />}
      <h3>Schedule configuration</h3>
      <p>Open the current readback from the agent. Use an earlier readback from the same private directory to prepare a restore.</p>
      {(["currentSchedule", "earlierSchedule"] as const).map(kind => (
        <label key={kind}>{labels[kind]}
          <input type="file" accept=".json,application/json" disabled={busy || (kind === "earlierSchedule" && !current)}
            onChange={event => void importDocuments(kind, event)} />
        </label>
      ))}
      {current && <ScheduleEditor key={JSON.stringify(current)} current={current} earlier={earlier}
        passiveCheckIds={maintenance?.passiveCheckIds ?? []} busy={busy} />}
    </details>
  );
}

function MaintenanceFindings({ maintenance }: { maintenance: Maintenance }) {
  const { report, evidence } = maintenance;
  const checks = new Map(report.checks.map(check => [check.id, check]));
  return (
    <section aria-label="Maintenance findings">
      <p>{report.evidenceScope === "synthetic" ? "Synthetic fixture evidence" : "Local recorded evidence"}</p>
      {report.backlog.length === 0 && <p>No grouped findings for the admitted checks.</p>}
      {report.backlog.map(group => (
        <details key={JSON.stringify([group.owner, group.failureKind])}>
          <summary>{group.owner} · {group.failureKind}</summary>
          <p>{group.failures} recorded {group.failures === 1 ? "failure" : "failures"}</p>
          <p>Next action <code>{group.nextAction}</code></p>
          {group.checkIds.map(id => {
            const outcome = checks.get(id);
            const row = evidence.get(id);
            return (
              <details key={id}>
                <summary>{id} · {outcome?.state}</summary>
                {row ? (
                  <dl className="grid gap-2">
                    <div><dt>Application · capability · identity · method</dt>
                      <dd>{row.applicationId} · {row.capabilityId} · {row.identityId} · {row.methodId}</dd></div>
                    <div><dt>Workspace</dt><dd><code>{row.workspaceRef}</code></dd></div>
                    {row.profileRef && <div><dt>Profile</dt><dd><code>{row.profileRef}</code></dd></div>}
                    <div><dt>Revision</dt><dd><code>{row.revision}</code></dd></div>
                    <div><dt>Evidence reference</dt><dd><code>{row.ref}</code> · {row.reason}</dd></div>
                    {row.evidenceKind && <div><dt>Evidence kind</dt><dd>{row.evidenceKind}</dd></div>}
                    {outcome?.limitationCount !== undefined &&
                      <div><dt>Recorded limitations</dt><dd>{outcome.limitationCount}</dd></div>}
                  </dl>
                ) : <p>No current evidence row. Check the earlier readiness packet for {id}.</p>}
              </details>
            );
          })}
        </details>
      ))}
      {report.checks.filter(check => check.status !== "checked").map(check => (
        <p key={check.id}>{check.id} · {check.status}{check.reason && <> · {check.reason}</>}</p>
      ))}
    </section>
  );
}

function ScheduleEditor({ current, earlier, passiveCheckIds, busy }: {
  current: ScheduleReadback;
  earlier?: ScheduleReadback;
  passiveCheckIds: string[];
  busy: boolean;
}) {
  const [draft, setDraft] = useState(current.schedule);
  const [interval, setInterval] = useState(String(current.schedule.intervalMinutes));
  const [feedback, setFeedback] = useState<{ message: string; error?: boolean }>();
  const checkIds = [...new Set([...passiveCheckIds, ...current.schedule.checkIds])].sort();

  function download(schedule: MaintenanceSchedule, restore: boolean) {
    try {
      const update = createScheduleUpdate(current, schedule);
      const type = "application/json";
      const url = URL.createObjectURL(new Blob([JSON.stringify(update, null, 2) + "\n"], { type }));
      const link = document.createElement("a");
      link.href = url;
      link.download = restore ? "family-schedule-restore.json" : "family-schedule-update.json";
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 0);
      setFeedback({ message: "Download requested. Apply the file with the agent, then open the new readback." });
    } catch {
      setFeedback({ error: true, message: "Check the schedule revision, interval and selected checks." });
    }
  }

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    download({ ...draft, intervalMinutes: Number(interval) }, false);
  }

  return (
    <>
      <p>Revision {current.revision} · {current.schedule.enabled ? "Enabled" : "Disabled"} · {current.schedule.intervalMinutes} minutes</p>
      {current.schedule.checkIds.length > 0 && <p>Configured checks {current.schedule.checkIds.join(", ")}</p>}
      <p>Configuration only. The agent applies revision-checked updates and runs no tests.</p>
      <form onSubmit={submit}>
        <fieldset disabled={busy}>
          <legend>Schedule update</legend>
          <label><input type="checkbox" checked={draft.enabled} onChange={event => {
            setDraft({ ...draft, enabled: event.target.checked });
          }} />Enable schedule configuration</label>
          <label>Interval in minutes
            <input type="number" required min={1} max={525600} step={1} value={interval}
              onChange={event => setInterval(event.target.value)} />
          </label>
          <fieldset>
            <legend>Checks</legend>
            {checkIds.length === 0 && <p>Open a maintenance packet to select passive checks.</p>}
            {checkIds.map(id => (
              <label key={id}><input type="checkbox" checked={draft.checkIds.includes(id)} onChange={event => {
                setDraft({ ...draft, checkIds: event.target.checked
                  ? [...draft.checkIds, id] : draft.checkIds.filter(checkId => checkId !== id) });
              }} />{id}</label>
            ))}
          </fieldset>
          <button type="submit">Download schedule update</button>
        </fieldset>
      </form>
      {earlier && (
        <div>
          <p>Restore revision {earlier.revision} as a new revision.</p>
          <button type="button" disabled={busy}
            onClick={() => download(earlier.schedule, true)}>Download schedule restore</button>
        </div>
      )}
      {feedback && <p role={feedback.error ? "alert" : "status"}>{feedback.message}</p>}
    </>
  );
}
