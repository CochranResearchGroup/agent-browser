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
type Settings = {
  revision: number;
  masterEnabled: boolean;
  globalEnabled: boolean;
  profiles: Map<string, ProfileSetting>;
};
type Change =
  | { setting: "master" | "global"; value: "on" | "off" }
  | { setting: "profile"; profile: string; value: ProfileChoice };

function parseSettings(payload: unknown): Settings | null {
  if (!payload || typeof payload !== "object") return null;
  const { revision, masterEnabled, globalEnabled, profiles } = payload as Record<string, unknown>;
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
  return { revision, masterEnabled, globalEnabled, profiles: verified };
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

  const refresh = useCallback(async () => {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    setWorking(true);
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
    window.addEventListener("focus", refresh);
    return () => {
      active.current?.abort();
      active.current = null;
      setSettings(null);
      setMessage("");
      setWorking(false);
      window.removeEventListener("focus", refresh);
    };
  }, [open, refresh]);

  async function save(change: Change) {
    if (!settings || active.current) return;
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
        notice = "Settings saved.";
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
    <Button type="button" variant="outline" size="sm" onClick={refresh} disabled={working}>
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
  </>;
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
