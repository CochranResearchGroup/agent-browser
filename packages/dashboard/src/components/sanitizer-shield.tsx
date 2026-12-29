"use client";

import { useEffect, useRef, useState } from "react";
import { Shield, ShieldAlert, ShieldCheck, ShieldOff, ShieldX } from "lucide-react";
import {
  Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger,
} from "@/components/ui/dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import {
  SanitizerProfileControls, SanitizerProtectionControls, type SanitizerControls,
} from "@/components/sanitizer-settings";

const RETRY_DELAYS_MS = [500, 1000, 2000];
const STATUS_REFRESH_MS = 5000;
const STATUS_URL = "/api/operator/sanitizer/status";
const PROTECTION_MODE = {
  "On": "active",
  "Off": "reduced",
  "Unavailable · Blocked": "blocked",
  "Unavailable · Passing through": "passthrough",
} as const;

const INDICATORS = {
  active: { label: "Protected", short: "Active", detail: "Sanitizer is protecting this tab’s agent observations.", icon: ShieldCheck, tone: "active" },
  disabled: { label: "Integration disabled", short: "Off", detail: "Agent Browser is operating with Sanitizer integration off.", icon: ShieldOff, tone: "disabled" },
  reduced: { label: "Optional edits off", short: "Reduced", detail: "Mandatory protection remains active with optional transformations disabled.", icon: ShieldAlert, tone: "reduced" },
  passthrough: { label: "Processor passthrough authorized", short: "Passing", detail: "Sanitizer’s owner has authorized passthrough during a processor outage.", icon: ShieldAlert, tone: "reduced" },
  blocked: { label: "Outage blocked", short: "Blocked", detail: "Protected agent observations are withheld during the outage.", icon: ShieldX, tone: "blocked" },
  unavailable: { label: "Status unavailable", short: "Offline", detail: "The dashboard could not confirm current protection.", icon: ShieldX, tone: "blocked" },
  unknown: { label: "Unknown or unconfigured", short: "Unknown", detail: "The dashboard has no verified status for this tab.", icon: Shield, tone: "unknown" },
  unconfigured: { label: "Unconfigured", short: "Setup", detail: "Configure a compatible shared Sanitizer service to enable protection.", icon: Shield, tone: "unknown" },
  noTab: { label: "No tab selected", short: "No tab", detail: "Select a live managed tab to see its effective protection.", icon: Shield, tone: "unknown" },
} as const;

const INSTALLATION = {
  unconfigured: ["Unconfigured", "Bind the Agent Browser supervisor to the compatible shared Sanitizer service."],
  absent: ["Absent", "Ask the Sanitizer owner to install a reviewed release that supports existing consumers, then bind the Agent Browser supervisor."],
  compatible: ["Compatible", "The configured Sanitizer installation is compatible."],
  incompatible: ["Incompatible", "Check the installed version before using this shared service."],
  unreachable: ["Unreachable", "Check the configured shared service connection."],
  changed: ["Changed", "The shared installation changed while it was being checked. Refresh the status."],
} as const;
const REGISTRATION = { registered: "Registered", unregistered: "Unregistered", unknown: "Unknown" } as const;
const CONNECTIVITY = { connected: "Connected", disconnected: "Disconnected", unknown: "Unknown" } as const;

const DASHBOARD_CONTEXT = /^\/sanitizer\/dashboard\/[a-f0-9]{64}$/;
const SELECTION_FIELDS = ["browserId", "tabId", "sessionId", "targetId", "profileId"] as const;
type SelectionIdentity = Record<typeof SELECTION_FIELDS[number], string | null>;

type OperatorStatus = {
  selection: SelectionIdentity | null;
  mode: typeof PROTECTION_MODE[keyof typeof PROTECTION_MODE] | "disabled";
  connected: boolean;
  lastDelivery: Date | null;
  editorUrl: string | null;
  previewUrl: string | null;
};

type SetupStatus = {
  integrationEnabled: boolean;
  installation: keyof typeof INSTALLATION;
  registration: keyof typeof REGISTRATION;
  connectivity: keyof typeof CONNECTIVITY;
  lastDelivery: Date | null;
};

type Selection = SelectionIdentity & { browserId: string; tabId: string; title: string; url: string | null };
type StatusRead = OperatorStatus | "unavailable" | "unknown";

function parseOperatorUrl(value: unknown): URL | null {
  if (typeof value !== "string" || value.length > 2048) return null;
  try {
    const url = new URL(value);
    if (url.href === value && url.protocol === "https:" && url.hostname
      && !url.username && !url.password
      && !url.search && !url.hash) return url;
  } catch {
    // An invalid or absent deployment binding supplies no destination.
  }
  return null;
}

function parseDelivery(value: unknown): Date | null | undefined {
  if (value === null) return null;
  if (typeof value !== "number" || value < 0) return undefined;
  const delivery = new Date(value * 1000);
  return Number.isFinite(delivery.valueOf()) ? delivery : undefined;
}

function parseStatus(value: unknown): OperatorStatus | null {
  if (!value || typeof value !== "object") return null;
  const { enabled, connected, protection, lastDelivery, editorUrl, previewUrl, selection } = value as Record<string, unknown>;
  let identity: SelectionIdentity | null = null;
  if (selection !== undefined) {
    if (!selection || typeof selection !== "object") return null;
    const bound = selection as Record<string, unknown>;
    if (!SELECTION_FIELDS.every(key => typeof bound[key] === "string" && bound[key])) return null;
    identity = bound as SelectionIdentity;
  }
  if (typeof enabled !== "boolean" || typeof connected !== "boolean") return null;
  if (!enabled && (connected || protection !== null)) return null;
  if (enabled && (typeof protection !== "string" || !Object.hasOwn(PROTECTION_MODE, protection)
    || (!connected && protection !== "Unavailable · Blocked"))) return null;
  const delivery = parseDelivery(lastDelivery);
  if (delivery === undefined) return null;
  const editor = connected || !enabled ? parseOperatorUrl(editorUrl) : null;
  const preview = connected ? parseOperatorUrl(previewUrl) : null;
  const context = editor?.pathname.slice(0, -"/editor".length) ?? "";
  const confirmedEditor = identity && DASHBOARD_CONTEXT.test(context) && editor?.pathname === context + "/editor"
    ? editor : null;

  return {
    selection: identity,
    connected,
    mode: enabled ? PROTECTION_MODE[protection as keyof typeof PROTECTION_MODE] : "disabled",
    lastDelivery: delivery,
    editorUrl: confirmedEditor?.href ?? null,
    previewUrl: preview?.pathname === context + "/diagnostics" && preview.origin === confirmedEditor?.origin ? preview.href : null,
  };
}

function parseSetup(value: unknown): SetupStatus | null {
  if (!value || typeof value !== "object") return null;
  const { integrationEnabled, installation, registration, connectivity, lastProtectedDelivery } = value as Record<string, unknown>;
  const lastDelivery = parseDelivery(lastProtectedDelivery);
  if (typeof integrationEnabled !== "boolean" || lastDelivery === undefined
    || typeof installation !== "string" || !Object.hasOwn(INSTALLATION, installation)
    || typeof registration !== "string" || !Object.hasOwn(REGISTRATION, registration)
    || typeof connectivity !== "string" || !Object.hasOwn(CONNECTIVITY, connectivity)) return null;
  return {
    integrationEnabled,
    installation: installation as keyof typeof INSTALLATION,
    registration: registration as keyof typeof REGISTRATION,
    connectivity: connectivity as keyof typeof CONNECTIVITY,
    lastDelivery,
  };
}

async function readOperatorStatus(path: string, signal: AbortSignal) {
  const response = await fetch(path, {
    cache: "no-store",
    credentials: "same-origin",
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(4000)]),
  });
  const noStore = /(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get("cache-control") ?? "");
  return {
    httpStatus: response.status,
    value: response.ok && noStore ? await response.json() as unknown : null,
  };
}

/** Only the server may authorize a human for a particular runtime and tab binding. */
function useSelectedStatus(path: string | null, key: string | null) {
  const [read, setRead] = useState<{ key: string | null; status: StatusRead }>({ key, status: "unknown" });
  const retry = useRef<(() => void) | null>(null);
  const invalidate = useRef<(() => void) | null>(null);
  if (read.key !== key) setRead({ key, status: "unknown" });

  useEffect(() => {
    if (!path) return;
    let current: AbortController | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let previouslyBound = false;
    let retryIndex = 0;

    const refresh = async () => {
      clearTimeout(timer);
      current?.abort();
      const request = new AbortController();
      current = request;
      let next: OperatorStatus | null = null;
      let httpStatus = 0;
      try {
        const reply = await readOperatorStatus(path, request.signal);
        httpStatus = reply.httpStatus;
        next = parseStatus(reply.value);
      } catch {
        // Read failures clear all private fields from the prior response.
      }
      if (request.signal.aborted) return;
      if (next) {
        previouslyBound = true;
        retryIndex = 0;
        setRead({ key, status: next });
        timer = setTimeout(refresh, STATUS_REFRESH_MS);
        return;
      }

      const denied = httpStatus === 401 || httpStatus === 403;
      const transportFailure = httpStatus === 0 || httpStatus >= 500;
      const retryable = !denied && (previouslyBound || transportFailure);
      // The backend also uses 404 for a missing or mismatched operator binding.
      const unavailable = retryable && httpStatus !== 404;
      setRead({ key, status: unavailable ? "unavailable" : "unknown" });
      if (retryable && retryIndex < RETRY_DELAYS_MS.length) {
        timer = setTimeout(refresh, RETRY_DELAYS_MS[retryIndex++]);
      } else if (transportFailure || httpStatus === 404) {
        timer = setTimeout(refresh, STATUS_REFRESH_MS);
      }
    };

    const restart = () => {
      retryIndex = 0;
      setRead(current => current.key === key && typeof current.status === "object"
        ? { key, status: { ...current.status, editorUrl: null, previewUrl: null } }
        : current);
      void refresh();
    };
    retry.current = restart;
    invalidate.current = () => {
      setRead({ key, status: "unknown" });
      restart();
    };
    void refresh();
    const onVisible = () => {
      if (document.visibilityState === "visible") restart();
    };
    window.addEventListener("focus", restart);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearTimeout(timer);
      current?.abort();
      retry.current = null;
      invalidate.current = null;
      window.removeEventListener("focus", restart);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [path, key]);

  return { status: read.key === key ? read.status : "unknown", retry, invalidate };
}

function useSetupStatus() {
  const [setup, setSetup] = useState<SetupStatus | null>(null);
  const retry = useRef<(() => void) | null>(null);
  useEffect(() => {
    let current: AbortController | undefined;
    const refresh = async () => {
      current?.abort();
      const request = new AbortController();
      current = request;
      let next: SetupStatus | null = null;
      try {
        const reply = await readOperatorStatus(`${STATUS_URL}?action=setup`, request.signal);
        next = parseSetup(reply.value);
      } catch {
        // The panel can still show the independently bound tab status.
      }
      if (!request.signal.aborted) setSetup(next);
    };
    retry.current = refresh;
    void refresh();
    window.addEventListener("focus", refresh);
    return () => {
      current?.abort();
      retry.current = null;
      window.removeEventListener("focus", refresh);
    };
  }, []);
  return { setup, retry };
}

function setupIndicator(setup: SetupStatus | null) {
  if (!setup) return INDICATORS.noTab;
  if (setup.installation === "unconfigured") return INDICATORS.unconfigured;
  if (!setup.integrationEnabled) return INDICATORS.disabled;
  if (setup.installation !== "compatible" || setup.connectivity === "disconnected") {
    return INDICATORS.unavailable;
  }
  return INDICATORS.noTab;
}

function Delivery({ value }: { value: Date | null }) {
  return value ? <time dateTime={value.toISOString()}>{value.toLocaleString()}</time> : "None recorded";
}

function EditorLink({ url }: { url: string }) {
  return <a href={url} target="_blank" rel="noopener noreferrer">Open Sanitizer editor</a>;
}

export function SanitizerShield({ selection, controls }: {
  selection: Selection | null;
  controls: SanitizerControls;
}) {
  const path = selection ? `${STATUS_URL}?${new URLSearchParams({ browserId: selection.browserId, tabId: selection.tabId })}` : null;
  const selectionKey = selection
    ? JSON.stringify([...SELECTION_FIELDS.map(field => selection[field]), selection.url, selection.title])
    : null;
  const { status: read, retry, invalidate } = useSelectedStatus(path, selectionKey);
  const matchesSelection = typeof read !== "object" || !read.selection ||
    SELECTION_FIELDS.every(field => read.selection?.[field] === selection?.[field]);
  const status = matchesSelection ? read : "unknown";
  const { setup, retry: retrySetup } = useSetupStatus();
  const [open, setOpen] = useState(false);
  const revision = controls.settings?.revision;
  const previousRevision = useRef(revision);
  useEffect(() => {
    if (previousRevision.current !== undefined && revision !== previousRevision.current) {
      invalidate.current?.();
      retrySetup.current?.();
    }
    previousRevision.current = revision;
  }, [invalidate, retrySetup, revision]);
  const confirmed = typeof status === "object" ? status : null;
  const indicator = selection ? INDICATORS[typeof status === "object" ? status.mode : status] : setupIndicator(setup);
  const label = `Sanitizer: ${indicator.label}`;
  const Icon = indicator.icon;

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <TooltipProvider>
        <Tooltip>
          <DialogTrigger asChild>
            <TooltipTrigger asChild>
              <button type="button" className="sanitizer-shield" data-tone={indicator.tone} aria-label={label}>
                <Icon size={14} aria-hidden />
                <span aria-hidden>{indicator.short}</span>
              </button>
            </TooltipTrigger>
          </DialogTrigger>
          <TooltipContent side="right" sideOffset={4}>{indicator.detail}</TooltipContent>
        </Tooltip>
      </TooltipProvider>
      <DialogContent className="native-task-dialog sanitizer-panel">
        <DialogHeader>
          <DialogTitle>Sanitizer</DialogTitle>
          <DialogDescription>Protection for agent observations in Agent Browser.</DialogDescription>
        </DialogHeader>
        {confirmed?.mode === "blocked" && !confirmed.connected &&
          <p role="alert">Sanitizer is disconnected. Take a fresh observation once the service reconnects.
            To resume ordinary automation now, turn off the master switch in Protection settings.</p>}
        <Tabs defaultValue="overview">
          <TabsList className="sanitizer-sections" aria-label="Sanitizer sections">
            <TabsTrigger value="overview">Overview</TabsTrigger>
            <TabsTrigger value="protection">Protection settings</TabsTrigger>
            <TabsTrigger value="profiles">Profiles and applications</TabsTrigger>
            <TabsTrigger value="rules">Rules and lists</TabsTrigger>
            <TabsTrigger value="diagnostics">Diagnostics and previews</TabsTrigger>
          </TabsList>
          <TabsContent value="overview">
            {selection && <p>Selected tab: <strong>{selection.title}</strong></p>}
            <p role="status"><strong>{indicator.label}</strong></p>
            <p>{selection ? indicator.detail : INDICATORS.noTab.detail}</p>
            {confirmed && <dl>
              {confirmed.selection?.profileId && <div><dt>Profile</dt><dd>{confirmed.selection.profileId}</dd></div>}
              <div><dt>Connection</dt><dd>{confirmed.connected ? "Connected" : "Disconnected"}</dd></div>
              <div><dt>Last protected delivery</dt><dd><Delivery value={confirmed.lastDelivery} /></dd></div>
            </dl>}
            {confirmed?.editorUrl && <EditorLink url={confirmed.editorUrl} />}
            {selection && !confirmed && <button type="button" onClick={() => retry.current?.()}>Retry status</button>}
          </TabsContent>
          <TabsContent value="protection">
            <SanitizerProtectionControls controls={controls} tabStatus={selection ? indicator.label : "No tab selected"} />
          </TabsContent>
          <TabsContent value="profiles">
            <SanitizerProfileControls key={selection?.profileId} controls={controls} selectedProfile={selection?.profileId ?? null} />
          </TabsContent>
          <TabsContent value="rules">
            {confirmed?.editorUrl
              ? <><p>Assign shared lists to applications and profiles, and review affected consumers before applying a draft.</p>
                <EditorLink url={confirmed.editorUrl} /></>
              : <p>The shared editor requires a verified operator binding for a live managed tab.</p>}
          </TabsContent>
          <TabsContent value="diagnostics">
            {setup ? <>
              <dl>
                <div><dt>Shared installation</dt><dd>{INSTALLATION[setup.installation][0]}</dd></div>
                <div><dt>Registration</dt><dd>{REGISTRATION[setup.registration]}</dd></div>
                <div><dt>Service connectivity</dt><dd>{CONNECTIVITY[setup.connectivity]}</dd></div>
                <div><dt>Last protected service delivery</dt><dd><Delivery value={setup.lastDelivery} /></dd></div>
              </dl>
              <p>{INSTALLATION[setup.installation][1]}</p>
            </> : <p>Shared Sanitizer setup is unverified. Check that the dashboard operator has access and that the Agent Browser supervisor is bound to the shared service.</p>}
            {confirmed?.previewUrl
              ? <p><a href={confirmed.previewUrl} target="_blank" rel="noopener noreferrer">Open private previews</a></p>
              : <p>Private previews require an authorized connection to the selected tab.</p>}
            <button type="button" onClick={() => retrySetup.current?.()}>Refresh setup diagnostics</button>
          </TabsContent>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}
