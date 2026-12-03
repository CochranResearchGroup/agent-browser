"use client";

import { useEffect, useRef, useState } from "react";

type Props = {
  profileId: string;
  disabled?: boolean;
  onPendingChange?: (pending: boolean) => void;
};

function handoffFailure(code: string | undefined): string {
  switch (code) {
    case "google_remote_view_control_owner_unverified":
      return "Take control requires a verified running automation browser.";
    case "google_remote_view_control_profile_busy":
      return "The selected profile is busy with another owner.";
    case "google_remote_view_control_unconfirmed":
      return "Im Receipts could not confirm the handoff. Check the selected browser before retrying.";
    case "google_browser_profile_not_enrolled":
      return "This profile is outside Im Receipts enrollment.";
    default:
      return "Im Receipts could not transfer control of the selected browser.";
  }
}

/** Explicitly request ownership for the profile selected in the browser dialog. */
export function ImReceiptsTakeControl({ profileId, disabled = false, onPendingChange }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef<AbortController | null>(null);

  useEffect(() => () => pending.current?.abort(), [profileId]);

  if (profileId.length > 128 || !/^im-receipts-google-[a-z0-9-]+$/.test(profileId)) {
    return null;
  }

  async function takeControl() {
    if (disabled || pending.current) return;
    const controller = new AbortController();
    pending.current = controller;
    setBusy(true);
    setError(null);
    onPendingChange?.(true);
    try {
      const response = await fetch("/api/service/im-receipts/take-control", {
        method: "POST",
        mode: "same-origin",
        credentials: "same-origin",
        redirect: "error",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ profileId, operationId: crypto.randomUUID() }),
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(150000)]),
      });
      const result = await response.json() as {
        success?: boolean;
        data?: { url?: string };
        error?: string;
      };
      if (controller.signal.aborted) return;
      if (!response.ok || result.success !== true || typeof result.data?.url !== "string") {
        setError(handoffFailure(result.error));
        return;
      }

      const viewer = new URL(result.data.url);
      if (viewer.protocol !== "https:" || viewer.username || viewer.password ||
          viewer.search || viewer.hash || !/^\/view\/[a-z0-9-]{1,128}$/i.test(viewer.pathname)) {
        setError("The Remote View address is invalid.");
        return;
      }
      window.location.assign(viewer.href);
    } catch {
      if (!controller.signal.aborted) {
        setError("The browser handoff result is unconfirmed. Check the selected browser before retrying.");
      }
    } finally {
      pending.current = null;
      setBusy(false);
      onPendingChange?.(false);
    }
  }

  return (
    <>
      <button type="button" disabled={disabled || busy} onClick={() => void takeControl()}>
        {busy ? "Taking control…" : "Take control"}
      </button>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
