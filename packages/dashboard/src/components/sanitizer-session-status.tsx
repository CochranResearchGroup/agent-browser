"use client";

import { useEffect, useState } from "react";

const EDITOR_URL = "https://sanitizer.ecochran.dyndns.org/";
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
};

function parseStatus(value: unknown): OperatorStatus | null {
  if (!value || typeof value !== "object") return null;
  const { enabled, connected, protection, lastDelivery } = value as Record<string, unknown>;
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
  };
}

/** The server authorizes the human and resolves these selection IDs to its own runtime binding. */
export function SanitizerSessionStatus({ browserId, tabId }: { browserId: string; tabId: string }) {
  const [status, setStatus] = useState<OperatorStatus | null>(null);
  useEffect(() => {
    const path = `/api/operator/sanitizer/status?${new URLSearchParams({ browserId, tabId })}`;
    let current: AbortController | null = null;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      clearTimeout(timer);
      current?.abort();
      const request = new AbortController();
      current = request;
      let next: OperatorStatus | null = null;
      try {
        const response = await fetch(path, {
          cache: "no-store",
          redirect: "error",
          signal: AbortSignal.any([request.signal, AbortSignal.timeout(4000)]),
        });
        if (response.ok && /(?:^|,)\s*no-store\s*(?:,|$)/i.test(response.headers.get("cache-control") ?? "")) {
          next = parseStatus(await response.json());
        }
      } catch {
        // A missing operator binding or a failed read never creates an editor link.
      }
      if (request.signal.aborted) return;
      setStatus(next);
      if (next) timer = setTimeout(refresh, 5000);
    };

    void refresh();
    window.addEventListener("focus", refresh);
    return () => {
      clearTimeout(timer);
      current?.abort();
      window.removeEventListener("focus", refresh);
    };
  }, [browserId, tabId]);

  if (!status) return null;
  const delivery = status.lastDelivery;
  return <div className="native-sanitizer-status" role="group" aria-label="Sanitizer status">
    <dl>
      <div><dt>Protection</dt><dd>{status.protection}</dd></div>
      <div><dt>Connection</dt><dd>{status.connected ? "Connected" : "Disconnected"}</dd></div>
      <div><dt>Last protected delivery</dt><dd>{delivery
        ? <time dateTime={delivery.toISOString()}>{delivery.toLocaleString()}</time>
        : "None recorded"}</dd></div>
    </dl>
    <a href={EDITOR_URL} target="_blank" rel="noopener noreferrer">Open Sanitizer editor</a>
  </div>;
}
