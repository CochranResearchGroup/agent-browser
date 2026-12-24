"use client";

import { useEffect, useRef, useState } from "react";

const RETRY_DELAYS_MS = [500, 1000, 2000];
const PROTECTION_LABELS = {
  "On": "Protected",
  "Off": "Optional edits off",
  "Unavailable · Blocked": "Outage blocked",
  "Unavailable · Passing through": "Processor passthrough authorized",
} as const;

type OperatorStatus = {
  connected: boolean;
  protection: string;
  lastDelivery: Date | null;
  editorUrl: string | null;
};

function parseEditorUrl(value: unknown): string | null {
  if (typeof value !== "string" || value.length > 2048) return null;
  try {
    const url = new URL(value);
    if (url.href === value && url.protocol === "https:" && url.hostname
      && !url.username && !url.password && url.pathname === "/editor"
      && !url.search && !url.hash) return value;
  } catch {
    // An invalid or absent deployment binding supplies no destination.
  }
  return null;
}

function parseStatus(value: unknown): OperatorStatus | null {
  if (!value || typeof value !== "object") return null;
  const { enabled, connected, protection, lastDelivery, editorUrl } = value as Record<string, unknown>;
  if (typeof enabled !== "boolean" || typeof connected !== "boolean") return null;
  if (!enabled && (connected || protection !== null)) return null;
  if (enabled && (typeof protection !== "string" || !Object.hasOwn(PROTECTION_LABELS, protection)
    || (!connected && protection !== "Unavailable · Blocked"))) return null;
  if (lastDelivery !== null && (typeof lastDelivery !== "number" || lastDelivery < 0)) return null;
  const delivery = lastDelivery === null ? null : new Date(lastDelivery * 1000);
  if (delivery && !Number.isFinite(delivery.valueOf())) return null;

  return {
    connected,
    protection: enabled ? PROTECTION_LABELS[protection as keyof typeof PROTECTION_LABELS] : "Integration disabled",
    lastDelivery: delivery,
    editorUrl: parseEditorUrl(editorUrl),
  };
}

/** The server authorizes the human and resolves these selection IDs to its own runtime binding. */
export function SanitizerSessionStatus({ browserId, tabId }: { browserId: string; tabId: string }) {
  const [status, setStatus] = useState<OperatorStatus | "unavailable" | null>(null);
  const retry = useRef<(() => void) | null>(null);
  useEffect(() => {
    const path = `/api/operator/sanitizer/status?${new URLSearchParams({ browserId, tabId })}`;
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
      let denied = false;
      try {
        const response = await fetch(path, {
          cache: "no-store",
          redirect: "error",
          signal: AbortSignal.any([request.signal, AbortSignal.timeout(4000)]),
        });
        denied = response.status === 401 || response.status === 403;
        if (response.ok && /(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get("cache-control") ?? "")) {
          next = parseStatus(await response.json());
        }
      } catch {
        // A missing operator binding or a failed read never creates an editor link.
      }
      if (request.signal.aborted) return;
      if (next) {
        previouslyBound = true;
        retryIndex = 0;
        setStatus(next);
        timer = setTimeout(refresh, 5000);
      } else if (previouslyBound) {
        setStatus("unavailable");
        if (!denied && retryIndex < RETRY_DELAYS_MS.length) {
          timer = setTimeout(refresh, RETRY_DELAYS_MS[retryIndex++]);
        }
      }
    };

    const restart = () => {
      retryIndex = 0;
      void refresh();
    };
    retry.current = restart;
    void refresh();
    window.addEventListener("focus", restart);
    return () => {
      clearTimeout(timer);
      current?.abort();
      retry.current = null;
      window.removeEventListener("focus", restart);
    };
  }, [browserId, tabId]);

  if (!status) return null;
  if (status === "unavailable") {
    return <div className="native-sanitizer-status" role="group" aria-label="Sanitizer status">
      <p role="status">Sanitizer status unavailable</p>
      <button type="button" onClick={() => retry.current?.()}>Retry status</button>
    </div>;
  }
  const delivery = status.lastDelivery;
  return <div className="native-sanitizer-status" role="group" aria-label="Sanitizer status">
    <dl>
      <div><dt>Protection</dt><dd>{status.protection}</dd></div>
      <div><dt>Connection</dt><dd>{status.connected ? "Connected" : "Disconnected"}</dd></div>
      <div><dt>Last protected delivery</dt><dd>{delivery
        ? <time dateTime={delivery.toISOString()}>{delivery.toLocaleString()}</time>
        : "None recorded"}</dd></div>
    </dl>
    {status.editorUrl && <a href={status.editorUrl} target="_blank" rel="noopener noreferrer">Open Sanitizer editor</a>}
  </div>;
}
