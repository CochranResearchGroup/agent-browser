"use client";

import { useEffect, useRef, useState } from "react";
import {
  inspectManualBrowserLaunch, knownManualBuilds, ManualBrowserLaunchNotRecorded,
  ManualBrowserLaunchRefusal, openManualBrowser, rememberManualBuilds,
  type ManualBrowserIntent, type ManualBrowserOpened,
} from "@/lib/manual-browser-launch";

type LaunchPhase = "opening" | "uncertain" | "failed" | "ready";
export interface WorkspaceLaunch {
  operationId: string;
  browser: string;
  version?: string;
  intent?: ManualBrowserIntent;
  phase: LaunchPhase;
  message?: string;
  result?: ManualBrowserOpened;
}

const oldPendingKey = "agent-browser-pending-manual-launch";
const validId = (value: unknown): value is string =>
  typeof value === "string" && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value);

function restore(key: string): WorkspaceLaunch | null {
  try {
    const saved = JSON.parse(sessionStorage.getItem(key) ?? "null");
    if (validId(saved?.operationId) && typeof saved.browser === "string" &&
        (!saved.intent || saved.intent.operationId === saved.operationId)) {
      return { ...saved, phase: saved.phase === "failed" ? "failed" : "uncertain" };
    }
    const old = sessionStorage.getItem(oldPendingKey);
    if (validId(old)) return { operationId: old, browser: "browser", phase: "uncertain" };
  } catch { /* The workspace remains usable with storage disabled. */ }
  return null;
}

/** One durable owner request per launch. Only the original identity may be retried. */
export function useWorkspaceLaunch(operator: string, onOpened: (result: ManualBrowserOpened, follow: boolean) => void) {
  const key = `agent-browser.workspace-launch.v2:${operator}`;
  const [row, setRow] = useState<WorkspaceLaunch | null>(null);
  const current = useRef<WorkspaceLaunch | null>(null);
  const flight = useRef(false);
  const following = useRef(true);
  const active = useRef(true);
  const ownerEpoch = useRef(0);
  const opened = useRef(onOpened);
  opened.current = onOpened;

  function publish(next: WorkspaceLaunch | null) {
    if (!active.current) return;
    current.current = next;
    setRow(next);
    try {
      if (next && next.phase !== "ready") sessionStorage.setItem(key, JSON.stringify(next));
      else sessionStorage.removeItem(key);
      sessionStorage.removeItem(oldPendingKey);
    } catch { /* In-memory single-flight still owns this operation. */ }
  }

  async function run(original: WorkspaceLaunch, inspectFirst: boolean, allowSubmit: boolean) {
    if (flight.current || !active.current) return;
    const epoch = ownerEpoch.current;
    flight.current = true;
    publish({ ...original, phase: "opening", message: undefined });
    const isCurrent = () => active.current && epoch === ownerEpoch.current && current.current?.operationId === original.operationId;
    try {
      let result: ManualBrowserOpened | undefined;
      if (inspectFirst) {
        try { result = await inspectManualBrowserLaunch(original.operationId); }
        catch (error) {
          if (!(error instanceof ManualBrowserLaunchNotRecorded)) throw error;
          if (!allowSubmit || !original.intent) {
            if (isCurrent()) publish({ ...original, phase: original.intent ? "uncertain" : "failed", message: "The owner has no record of this launch. Retry the original choice." });
            return;
          }
          // A delayed original POST can still arrive. Both POSTs use the same
          // immutable intent and ID, which the owner deduplicates before effects.
        }
      }
      if (!result && original.intent) {
        try { result = await openManualBrowser(original.intent); }
        catch (error) {
          if (error instanceof ManualBrowserLaunchRefusal) throw error;
          // Losing the response does not lose the allocation. Read it back once
          // immediately; further reads are driven by the operator's Retry.
          try { result = await inspectManualBrowserLaunch(original.operationId); }
          catch (readError) {
            if (readError instanceof ManualBrowserLaunchNotRecorded) throw readError;
            throw error;
          }
        }
      }
      if (result && isCurrent()) {
        publish({ ...original, phase: "ready", result, message: undefined });
        opened.current(result, following.current);
      }
    } catch (error) {
      if (!isCurrent()) return;
      if (error instanceof ManualBrowserLaunchRefusal) {
        if (error.buildUnavailable) {
          rememberManualBuilds(knownManualBuilds().filter(build => build.id !== original.intent?.buildSelection.buildId));
        }
        const message = error.buildUnavailable
          ? `${original.browser} ${original.version ?? ""} is no longer available at the selected build. Choose an installed build or retry after restoring it.`
          : error.message;
        publish({ ...original, phase: "failed", message });
      } else {
        const cause = error instanceof Error ? error.message : "The browser service could not be reached.";
        publish({ ...original, phase: "uncertain", message: `${cause} Retry checks the original launch.` });
      }
    } finally { if (isCurrent()) flight.current = false; }
  }

  useEffect(() => {
    ownerEpoch.current++;
    active.current = true;
    flight.current = false;
    const saved = restore(key);
    publish(saved);
    if (saved?.phase === "uncertain") {
      following.current = false;
      void run(saved, true, false);
    }
    return () => { active.current = false; current.current = null; };
    // The stored operation belongs to this signed-in workspace.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  function start(intent: ManualBrowserIntent, browser: string, version?: string) {
    following.current = true;
    if (flight.current || current.current?.phase === "uncertain") return;
    const operationId = current.current?.phase === "failed" && !current.current.intent
      ? current.current.operationId : intent.operationId;
    void run({ operationId, intent: { ...intent, operationId }, browser, version, phase: "opening" }, false, true);
  }

  function retry() {
    const original = current.current;
    if (!original || flight.current) return;
    following.current = true;
    void run(original, true, true);
  }

  return {
    row, start, retry,
    follow: () => { following.current = true; },
    leave: () => { following.current = false; },
    clearReady: () => { if (current.current?.phase === "ready") publish(null); },
  };
}
