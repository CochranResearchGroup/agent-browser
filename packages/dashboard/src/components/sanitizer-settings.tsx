"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";

const SETTINGS_URL = "/api/operator/sanitizer/settings";
const PROFILE_CHOICES = {
  inherit: "Inherit",
  enabled: "Always enabled",
  disabled: "Always disabled",
} as const;

type ProfileChoice = keyof typeof PROFILE_CHOICES;
type ProfileSetting = { configured: ProfileChoice; effectiveEnabled: boolean };
type Override = {
  id: string;
  operator: string;
  agent: string;
  scope: "task" | "session" | "profile" | "global";
  target: string | null;
  enabled: boolean;
  expiresAt: number;
};
type Scope = Override["scope"];
type GlobalSuspension = {
  id: string;
  operator: string;
  agent: string | null;
  expiresAt: number;
  remainingSeconds: number;
  receivedAt: number;
};
type Activity = {
  revision: number;
  id: string | null;
  operator: string;
  agent: string | null;
  scope: Scope;
  target: string | null;
  action: string;
  outcome: string;
  expiresAt: number | null;
  restoredRevision: number | null;
};
type Settings = {
  revision: number;
  masterEnabled: boolean;
  globalEnabled: boolean;
  profiles: Map<string, ProfileSetting>;
  overrides: { entries: Override[]; clockQualified: boolean } | null;
  globalSuspension: GlobalSuspension | null;
  standing: Map<string, ProfileChoice>;
  activity: Activity[] | null;
};
type Change =
  | { setting: "master" | "global"; value: "on" | "off" }
  | { setting: "profile" | "standing-override"; profile: string; value: ProfileChoice }
  | { setting: "revoke-override" | "suspend-global"; value: string };

const identifier = (value: unknown): value is string =>
  typeof value === "string" && /^[A-Za-z0-9_@.:-]{1,160}$/.test(value);

const overrideId = (value: unknown): value is string =>
  typeof value === "string" && /^[a-f0-9]{32}$/.test(value);

const utcSeconds = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 253402300799;

const validScope = (value: unknown): value is Scope =>
  value === "task" || value === "session" || value === "profile" || value === "global";

const validChoice = (value: unknown): value is ProfileChoice =>
  typeof value === "string" && Object.hasOwn(PROFILE_CHOICES, value);

const ACTIVITY_OUTCOMES: Record<string, string> = {
  active: "Active", applied: "Applied", completed: "Completed", cancelled: "Cancelled",
  expired: "Expired", "clock-unavailable": "Restored when trusted time was unavailable",
  revoked: "Revoked", superseded: "Superseded", "re-enabled": "Re-enabled",
};

function activityLabel(action: string): string {
  switch (action) {
    case "suspend-global": return "Global suspension";
    case "override-on": return "Temporary enablement";
    case "override-off": return "Temporary disablement";
    default:
      if (action.startsWith("settings:standing-override:")) return "Standing task instruction";
      if (action.startsWith("settings:profile:")) return "Profile preference";
      if (action.startsWith("settings:master:")) return "Master switch";
      return "Global default";
  }
}

function parseActivity(value: unknown, revision: number): Settings["activity"] {
  if (!Array.isArray(value) || value.length > 100) return null;
  const result: Activity[] = [];
  for (const data of value) {
    if (!data || typeof data !== "object") return null;
    const { revision: order, id, operator, agent, scope, target, action, outcome, expiresAt, restoredRevision }
      = data as Record<string, unknown>;
    if (!(id === null || overrideId(id)) || !identifier(operator)
      || !(agent === null || identifier(agent)) || !validScope(scope)
      || !(scope === "global" ? target === null : identifier(target))
      || typeof action !== "string"
      || !/^(suspend-global|override-(on|off)|settings:(?:(?:global|master):(?:on|off)|(?:profile|standing-override):(?:inherit|enabled|disabled)))$/.test(action)
      || typeof outcome !== "string" || !Object.hasOwn(ACTIVITY_OUTCOMES, outcome)
      || !(expiresAt === null || utcSeconds(expiresAt))
      || typeof order !== "number" || !Number.isSafeInteger(order) || order < 0 || order > revision
      || !(restoredRevision === null || (typeof restoredRevision === "number"
        && Number.isSafeInteger(restoredRevision) && restoredRevision > order && restoredRevision <= revision))) return null;
    result.push({ revision: order, id, operator, agent, scope, target: target as string | null,
      action, outcome, expiresAt, restoredRevision });
  }
  return result;
}

function parseSuspension(value: unknown): GlobalSuspension | null {
  if (!value || typeof value !== "object") return null;
  const { id, operator, agent, expiresAt, remainingSeconds } = value as Record<string, unknown>;
  if (!overrideId(id) || !identifier(operator) || !(agent === null || identifier(agent))
    || !utcSeconds(expiresAt) || typeof remainingSeconds !== "number"
    || !Number.isSafeInteger(remainingSeconds) || remainingSeconds < 1 || remainingSeconds > 86400) return null;
  return { id, operator, agent, expiresAt, remainingSeconds, receivedAt: performance.now() };
}

function parseOverrides(entries: unknown, clockQualified: unknown): Settings["overrides"] {
  if (!Array.isArray(entries) || typeof clockQualified !== "boolean") return null;
  const verified: Override[] = [];
  for (const row of entries) {
    if (!row || typeof row !== "object") return null;
    const { id, operator, agent, scope, target, enabled, expiresAt } = row as Record<string, unknown>;
    if (!overrideId(id) || !identifier(operator) || !identifier(agent) || !validScope(scope)
      || (scope === "global" ? target !== null : !identifier(target))
      || typeof enabled !== "boolean" || !utcSeconds(expiresAt)) return null;
    verified.push({ id, operator, agent, scope, target: target as string | null, enabled, expiresAt });
  }
  return { entries: verified, clockQualified };
}

function parseSettings(payload: unknown): Settings | null {
  if (!payload || typeof payload !== "object") return null;
  const { revision, masterEnabled, globalEnabled, profiles, temporaryOverrides,
    temporaryOverridesClockQualified, globalSuspension: suspension, standingOverrides, activity }
    = payload as Record<string, unknown>;
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0
    || typeof masterEnabled !== "boolean" || typeof globalEnabled !== "boolean"
    || !profiles || typeof profiles !== "object" || Array.isArray(profiles)) return null;

  const globalSuspension = parseSuspension(suspension);
  if (suspension != null && !globalSuspension) return null;
  const verified = new Map<string, ProfileSetting>();
  for (const [profile, entry] of Object.entries(profiles)) {
    if (!entry || typeof entry !== "object") return null;
    const { configured, effectiveEnabled } = entry as Record<string, unknown>;
    if (!validChoice(configured) || typeof effectiveEnabled !== "boolean") return null;
    const enabled = configured === "inherit" ? globalEnabled : configured === "enabled";
    if (effectiveEnabled !== (masterEnabled && enabled && !globalSuspension)) return null;
    verified.set(profile, { configured, effectiveEnabled });
  }
  const standing = new Map<string, ProfileChoice>();
  if (standingOverrides && typeof standingOverrides === "object" && !Array.isArray(standingOverrides)) {
    for (const [profile, choice] of Object.entries(standingOverrides)) {
      if (verified.has(profile) && validChoice(choice)) standing.set(profile, choice);
    }
  }
  return {
    revision, masterEnabled, globalEnabled, profiles: verified, globalSuspension, standing,
    activity: parseActivity(activity, revision),
    overrides: parseOverrides(temporaryOverrides, temporaryOverridesClockQualified),
  };
}

async function requestSettings(signal: AbortSignal, mutation?: Change & { revision: number }) {
  const response = await fetch(SETTINGS_URL, {
    method: mutation ? "POST" : "GET",
    headers: mutation ? { "Content-Type": "application/json", "X-Agent-Browser-Sanitizer": "settings" } : undefined,
    body: mutation ? JSON.stringify(mutation) : undefined,
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(7000)]),
  });
  const noStore = /(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get("cache-control") ?? "");
  return {
    status: response.status,
    settings: response.ok && noStore ? parseSettings(await response.json()) : null,
  };
}

export function useSanitizerSettings() {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [message, setMessage] = useState("");
  const [working, setWorking] = useState(false);
  const active = useRef<AbortController | null>(null);

  const refresh = useCallback(async (background = false) => {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    if (!background) setWorking(true);
    let next: Settings | null = null;
    try {
      next = (await requestSettings(request.signal)).settings;
    } catch {
      // A read failure clears the last owner-bound configuration.
    }
    if (!request.signal.aborted) {
      active.current = null;
      setSettings(next);
      setWorking(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const refreshOnFocus = () => void refresh();
    window.addEventListener("focus", refreshOnFocus);
    const interval = window.setInterval(() => void refresh(true), 5000);
    return () => {
      active.current?.abort();
      active.current = null;
      window.removeEventListener("focus", refreshOnFocus);
      window.clearInterval(interval);
    };
  }, [refresh]);

  async function save(change: Change) {
    if (!settings || working) return;
    // A click takes precedence over a periodic read.
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    setWorking(true);
    setMessage("");
    let next: Settings | null = null;
    let notice = "Could not verify the save. Refresh settings before making another change.";
    try {
      const reply = await requestSettings(request.signal, { ...change, revision: settings.revision });
      next = reply.settings;
      if (next) {
        notice = change.setting === "revoke-override" ? "Temporary override revoked." : "Settings saved.";
      } else if (reply.status === 409) {
        notice = "Settings changed elsewhere. Review the refreshed values before saving.";
        next = (await requestSettings(request.signal)).settings;
      }
    } catch {
      // An uncertain write is never repeated.
    }
    if (!request.signal.aborted) {
      active.current = null;
      setSettings(next);
      setMessage(notice);
      setWorking(false);
    }
  }

  return { settings, message, working, refresh, save };
}

export type SanitizerControls = ReturnType<typeof useSanitizerSettings>;
type Controls = SanitizerControls;

function SettingsFeedback({ settings, message, working, refresh }: Controls) {
  return <>
    {!settings && !message && <p role="status">{working
      ? "Checking operator settings…"
      : "Settings unavailable. Check the operator connection to Agent Browser."}</p>}
    {message && <p role="status">{message}</p>}
    <Button type="button" variant="outline" size="sm" onClick={() => void refresh()} disabled={working}>
      Refresh settings
    </Button>
  </>;
}

export function SanitizerProtectionControls({ controls, tabStatus }: { controls: Controls; tabStatus: string }) {
  const { settings, working, save } = controls;
  return <>
    <dl>
      <div><dt>Master switch</dt><dd>{settings ? settings.masterEnabled ? "On" : "Off" : "Unverified"}</dd></div>
      <div><dt>Configured global default</dt><dd>{settings ? settings.globalEnabled ? "Enabled" : "Disabled" : "Unverified"}</dd></div>
      <div><dt>Effective tab protection</dt><dd>{tabStatus}</dd></div>
    </dl>
    {settings && <div className="flex flex-wrap gap-2 my-2">
      <Button type="button" variant="outline" size="sm" disabled={working}
        onClick={() => save({ setting: "master", value: settings.masterEnabled && !settings.globalSuspension ? "off" : "on" })}>
        {settings.globalSuspension ? "Re-enable Sanitizer now"
          : settings.masterEnabled ? "Turn master switch off" : "Turn master switch on"}
      </Button>
      <Button type="button" variant="outline" size="sm" disabled={working}
        onClick={() => save({ setting: "global", value: settings.globalEnabled ? "off" : "on" })}>
        {settings.globalEnabled ? "Disable by default" : "Enable by default"}
      </Button>
    </div>}
    <SettingsFeedback {...controls} />
    <TemporaryOverrides settings={settings} working={working} save={save} />
    <OverrideActivity settings={settings} working={working} save={save} />
  </>;
}

function TemporaryOverrides({ settings, working, save }: Pick<Controls, "settings" | "working" | "save">) {
  const overrides = settings?.overrides;
  const [duration, setDuration] = useState("300");
  if (!settings) return null;
  return <section className="mt-4" aria-labelledby="sanitizer-temporary-overrides">
    <h3 id="sanitizer-temporary-overrides">Temporary overrides</h3>
    <div className="flex flex-wrap items-center gap-2 my-2">
      <label>Suspension duration{" "}
        <select className="rounded border bg-background p-1" value={duration} disabled={working}
          onChange={event => setDuration(event.target.value)}>
          <option value="300">5 minutes</option>
          <option value="900">15 minutes</option>
          <option value="3600">1 hour</option>
        </select>
      </label>
      <Button type="button" variant="outline" size="sm" disabled={working}
        onClick={() => void save({ setting: "suspend-global", value: duration })}>
        Suspend across Agent Browser
      </Button>
    </div>
    {settings.globalSuspension && <p>
      Global suspension authorized by {settings.globalSuspension.operator}
      {settings.globalSuspension.agent && ` · executing agent ${settings.globalSuspension.agent}`}.
      Ends <OverrideDeadline expiresAt={settings.globalSuspension.expiresAt} />.
    </p>}
    {!overrides ? <p>Temporary override status unavailable.</p>
      : !overrides.entries.length ? <p>No active temporary overrides.</p>
      : <>
        {!overrides.clockQualified && <p role="status">Override deadlines are unverified. Affected agent requests are withheld.</p>}
        <ul className="space-y-2">
          {overrides.entries.map(({ id, operator, agent, scope, target, enabled, expiresAt }) => {
            return <li key={id}>
              <dl>
                <div><dt>Authorized by</dt><dd>{operator}</dd></div>
                <div><dt>Assigned agent</dt><dd>{agent}</dd></div>
                <div><dt>Scope</dt><dd className="capitalize">{scope === "global" ? "This agent · all profiles" : scope}{target && ` · ${target}`}</dd></div>
                <div><dt>Requested integration</dt><dd>{enabled ? "Enabled" : "Disabled"}</dd></div>
                <div><dt>Expires</dt><dd><OverrideDeadline expiresAt={expiresAt} /></dd></div>
              </dl>
              <Button type="button" variant="outline" size="sm" disabled={working}
                aria-label={`Revoke ${scope} override for ${agent}`}
                onClick={() => void save({ setting: "revoke-override", value: id })}>
                Revoke override
              </Button>
            </li>;
          })}
        </ul>
      </>}
  </section>;
}

export function SanitizerSuspensionWarning({ controls }: { controls: Controls }) {
  const suspension = controls.settings?.globalSuspension;
  const [now, setNow] = useState(0);

  useEffect(() => {
    if (!suspension) return;
    const tick = () => setNow(performance.now());
    tick();
    const interval = window.setInterval(tick, 250);
    return () => window.clearInterval(interval);
  }, [suspension]);

  if (!suspension) return null;
  const elapsed = Math.floor(Math.max(0, now - suspension.receivedAt) / 1000);
  const seconds = Math.max(0, suspension.remainingSeconds - elapsed);
  const minute = String(Math.floor(seconds / 60)).padStart(2, "0");
  const second = String(seconds % 60).padStart(2, "0");
  return <div role="alert" className="native-workspace-error sanitizer-suspension-warning">
    Sanitizer is suspended across Agent Browser.{" "}
    <span role="timer" aria-live="off">{seconds ? `${minute}:${second}` : "Checking restoration…"}</span>
    {" "}Scheduled end <OverrideDeadline expiresAt={suspension.expiresAt} />.
  </div>;
}

function OverrideDeadline({ expiresAt }: { expiresAt: number }) {
  const time = new Date(expiresAt * 1000);
  return <time dateTime={time.toISOString()}>{time.toLocaleString()}</time>;
}

function OverrideActivity({ settings, working, save }: Pick<Controls, "settings" | "working" | "save">) {
  const [expanded, setExpanded] = useState(false);
  const [scope, setScope] = useState("all");
  const [outcome, setOutcome] = useState("all");
  const entries = settings?.activity;
  if (!entries) return null;
  const filtered = entries.filter(entry => (scope === "all" || entry.scope === scope)
    && (outcome === "all" || entry.outcome === outcome)).reverse();
  return <details className="mt-4" onToggle={event => setExpanded(event.currentTarget.open)}>
    <summary>Override and settings activity</summary>
    {expanded && <>
    <div className="flex flex-wrap gap-2 my-2">
      <label>Activity scope{" "}
        <select className="rounded border bg-background p-1" value={scope} onChange={event => setScope(event.target.value)}>
          <option value="all">All scopes</option>
          <option value="task">Task</option>
          <option value="session">Session</option>
          <option value="profile">Profile</option>
          <option value="global">Global</option>
        </select>
      </label>
      <label>Activity outcome{" "}
        <select className="rounded border bg-background p-1" value={outcome} onChange={event => setOutcome(event.target.value)}>
          <option value="all">All outcomes</option>
          {Object.entries(ACTIVITY_OUTCOMES).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
        </select>
      </label>
    </div>
    {filtered.length ? <ul className="space-y-2">
      {filtered.map(entry => {
        const active = settings?.overrides?.entries.find(candidate => candidate.id === entry.id);
        const activeSuspension = settings?.globalSuspension?.id === entry.id;
        return <li key={entry.revision}>
          <dl>
            <div><dt>Action</dt><dd>{activityLabel(entry.action)}</dd></div>
            <div><dt>Authorized by</dt><dd>{entry.operator}</dd></div>
            {entry.agent && <div><dt>Executing agent</dt><dd>{entry.agent}</dd></div>}
            <div><dt>Scope</dt><dd className="capitalize">{entry.scope}{entry.target && ` · ${entry.target}`}</dd></div>
            {entry.expiresAt !== null && <div><dt>Expires</dt><dd><OverrideDeadline expiresAt={entry.expiresAt} /></dd></div>}
            <div><dt>Outcome</dt><dd>{ACTIVITY_OUTCOMES[entry.outcome]}</dd></div>
          </dl>
          {(active || activeSuspension) && entry.id && <Button type="button" variant="outline" size="sm"
            disabled={working} onClick={() => entry.id && void save({ setting: "revoke-override", value: entry.id })}>
            Revoke from activity
          </Button>}
        </li>;
      })}
    </ul> : <p>No matching activity in the latest 100 entries.</p>}
    </>}
  </details>;
}

export function SanitizerProfileControls({ controls, selectedProfile }: { controls: Controls; selectedProfile: string | null }) {
  const { settings, working, save } = controls;
  const [chosen, setChosen] = useState<string | null>(null);
  const profiles = settings?.profiles;
  const profile = chosen && profiles?.has(chosen) ? chosen
    : selectedProfile && profiles?.has(selectedProfile) ? selectedProfile
    : profiles?.keys().next().value ?? "";
  const mode = profiles?.get(profile);

  return <>
    <dl><div><dt>Application</dt><dd>Agent Browser</dd></div></dl>
    {mode && profiles ? <>
      <div className="flex flex-wrap gap-2 my-2">
        <label>Profile{" "}
          <select className="rounded border bg-background p-1" value={profile} disabled={working}
            onChange={event => setChosen(event.target.value)}>
            {[...profiles.keys()].map(id => <option key={id} value={id}>{id}</option>)}
          </select>
        </label>
        <label>Configured choice{" "}
          <select className="rounded border bg-background p-1" value={mode.configured} disabled={working}
            onChange={event => {
              const choice = event.target.value;
              if (Object.hasOwn(PROFILE_CHOICES, choice)) void save({ setting: "profile", profile, value: choice as ProfileChoice });
            }}>
            {Object.entries(PROFILE_CHOICES).map(([id, label]) => <option key={id} value={id}>{label}</option>)}
          </select>
        </label>
      </div>
      {settings?.standing.has(profile) && <label>Standing task instruction{" "}
        <select className="rounded border bg-background p-1" value={settings.standing.get(profile)} disabled={working}
          onChange={event => {
            if (validChoice(event.target.value)) void save({
              setting: "standing-override", profile, value: event.target.value,
            });
          }}>
          <option value="inherit">None</option>
          <option value="enabled">Enable for each task</option>
          <option value="disabled">Disable for each task</option>
        </select>
      </label>}
      <dl><div><dt>Effective integration setting</dt><dd>{mode.effectiveEnabled ? "Enabled" : "Disabled"}</dd></div></dl>
    </> : settings && <p>No managed profiles are available.</p>}
    <SettingsFeedback {...controls} />
  </>;
}
