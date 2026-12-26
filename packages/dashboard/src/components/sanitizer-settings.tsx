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
type Settings = {
  revision: number;
  masterEnabled: boolean;
  globalEnabled: boolean;
  profiles: Map<string, ProfileSetting>;
  overrides: { entries: Override[]; clockQualified: boolean } | null;
};
type Change =
  | { setting: "master" | "global"; value: "on" | "off" }
  | { setting: "profile"; profile: string; value: ProfileChoice }
  | { setting: "revoke-override"; value: string };

function parseOverrides(entries: unknown, clockQualified: unknown): Settings["overrides"] {
  if (!Array.isArray(entries) || typeof clockQualified !== "boolean") return null;
  const verified: Override[] = [];
  const identifier = (value: unknown): value is string =>
    typeof value === "string" && /^[A-Za-z0-9_@.:-]{1,160}$/.test(value);
  for (const row of entries) {
    if (!row || typeof row !== "object") return null;
    const { id, operator, agent, scope, target, enabled, expiresAt } = row as Record<string, unknown>;
    if (typeof id !== "string" || !/^[a-f0-9]{32}$/.test(id)
      || !identifier(operator) || !identifier(agent)
      || (scope !== "task" && scope !== "session" && scope !== "profile" && scope !== "global")
      || (scope === "global" ? target !== null : !identifier(target))
      || typeof enabled !== "boolean"
      || typeof expiresAt !== "number" || !Number.isSafeInteger(expiresAt)
      || expiresAt < 0 || expiresAt > 253402300799) return null;
    verified.push({ id, operator, agent, scope, target: target as string | null, enabled, expiresAt });
  }
  return { entries: verified, clockQualified };
}

function parseSettings(payload: unknown): Settings | null {
  if (!payload || typeof payload !== "object") return null;
  const { revision, masterEnabled, globalEnabled, profiles, temporaryOverrides, temporaryOverridesClockQualified }
    = payload as Record<string, unknown>;
  if (typeof revision !== "number" || !Number.isSafeInteger(revision) || revision < 0
    || typeof masterEnabled !== "boolean" || typeof globalEnabled !== "boolean"
    || !profiles || typeof profiles !== "object" || Array.isArray(profiles)) return null;

  const verified = new Map<string, ProfileSetting>();
  for (const [profile, entry] of Object.entries(profiles)) {
    if (!entry || typeof entry !== "object") return null;
    const { configured, effectiveEnabled } = entry as Record<string, unknown>;
    if (typeof configured !== "string" || !Object.hasOwn(PROFILE_CHOICES, configured)
      || typeof effectiveEnabled !== "boolean") return null;
    const enabled = configured === "inherit" ? globalEnabled : configured === "enabled";
    if (effectiveEnabled !== (masterEnabled && enabled)) return null;
    verified.set(profile, { configured: configured as ProfileChoice, effectiveEnabled });
  }
  return {
    revision, masterEnabled, globalEnabled, profiles: verified,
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

export function useSanitizerSettings(open: boolean, onChange: () => void) {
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
    if (!open) return;
    void refresh();
    const refreshOnFocus = () => void refresh();
    window.addEventListener("focus", refreshOnFocus);
    const interval = window.setInterval(() => void refresh(true), 5000);
    return () => {
      active.current?.abort();
      active.current = null;
      setSettings(null);
      setMessage("");
      setWorking(false);
      window.removeEventListener("focus", refreshOnFocus);
      window.clearInterval(interval);
    };
  }, [open, refresh]);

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
      onChange();
    }
  }

  return { settings, message, working, refresh, save };
}

type Controls = ReturnType<typeof useSanitizerSettings>;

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
        onClick={() => save({ setting: "master", value: settings.masterEnabled ? "off" : "on" })}>
        {settings.masterEnabled ? "Turn master switch off" : "Turn master switch on"}
      </Button>
      <Button type="button" variant="outline" size="sm" disabled={working}
        onClick={() => save({ setting: "global", value: settings.globalEnabled ? "off" : "on" })}>
        {settings.globalEnabled ? "Disable by default" : "Enable by default"}
      </Button>
    </div>}
    <SettingsFeedback {...controls} />
    <TemporaryOverrides settings={settings} working={working} save={save} />
  </>;
}

function TemporaryOverrides({ settings, working, save }: Pick<Controls, "settings" | "working" | "save">) {
  const overrides = settings?.overrides;
  if (!settings) return null;
  return <section className="mt-4" aria-labelledby="sanitizer-temporary-overrides">
    <h3 id="sanitizer-temporary-overrides">Temporary overrides</h3>
    {!overrides ? <p>Temporary override status unavailable.</p>
      : !overrides.entries.length ? <p>No active temporary overrides.</p>
      : <>
        {!overrides.clockQualified && <p role="status">Override deadlines are unverified. Affected agent requests are withheld.</p>}
        <ul className="space-y-2">
          {overrides.entries.map(({ id, operator, agent, scope, target, enabled, expiresAt }) => {
            const end = new Date(expiresAt * 1000);
            return <li key={id}>
              <dl>
                <div><dt>Authorized by</dt><dd>{operator}</dd></div>
                <div><dt>Assigned agent</dt><dd>{agent}</dd></div>
                <div><dt>Scope</dt><dd className="capitalize">{scope === "global" ? "This agent · all profiles" : scope}{target && ` · ${target}`}</dd></div>
                <div><dt>Requested integration</dt><dd>{enabled ? "Enabled" : "Disabled"}</dd></div>
                <div><dt>Expires</dt><dd><time dateTime={end.toISOString()}>{end.toLocaleString()}</time></dd></div>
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
      <dl><div><dt>Effective integration setting</dt><dd>{mode.effectiveEnabled ? "Enabled" : "Disabled"}</dd></div></dl>
    </> : settings && <p>No managed profiles are available.</p>}
    <SettingsFeedback {...controls} />
  </>;
}
