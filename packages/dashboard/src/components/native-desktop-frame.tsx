"use client";

import { useEffect, useRef, useState } from "react";

export type NativeWorkspaceApi = {
  isConnected: () => boolean;
  activateWindow: (generation: number, windowId: number) => Promise<void>;
};
type NativeWindow = Window & { RemoteViewWorkspace?: NativeWorkspaceApi };
type State = "connecting" | "ready" | "page-loaded" | "viewer-page" | "viewer-access" | "viewer-stream";

/** Observe the native viewer's connection status without sending input or
 * reading inventory. Reconnect reloads only the selected native route. */
export function NativeDesktopFrame({ src, desktopId, onConnectionChange, handoffUrl }: {
  src: string;
  desktopId?: string;
  onConnectionChange?: (api: NativeWorkspaceApi | null) => void;
  handoffUrl?: string;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [loaded, setLoaded] = useState<{ attempt: number } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [state, setState] = useState<State>("connecting");
  useEffect(() => {
    if (state !== "connecting") return;
    const deadline = window.setTimeout(() => {
      setState(loaded?.attempt === attempt ? "viewer-stream" : "viewer-page");
    }, 15000);
    return () => window.clearTimeout(deadline);
  }, [state, loaded, attempt]);

  useEffect(() => {
    const element = frame.current;
    let observer: MutationObserver | undefined;
    try {
      const win = element?.contentWindow as NativeWindow | null;
      if (loaded?.attempt === attempt && win && win.location.href !== "about:blank") {
        const doc = win.document;
        if (doc.body?.id !== "viewer" || doc.body.dataset.workspace !== "true") {
          setState("viewer-page");
        } else {
          const status = doc.getElementById("connection-status");
          const observe = () => {
            const api = win.RemoteViewWorkspace;
            if (api?.isConnected() || (!api && status?.dataset.state === "connected")) {
              setState("ready");
              onConnectionChange?.(api ?? null);
            } else {
              onConnectionChange?.(null);
              if (!status && !api) setState("page-loaded"); // Older viewers expose only the page boundary.
              else if (status?.dataset.state === "error" || status?.dataset.state === "disconnected") setState("viewer-stream");
              else setState("connecting");
            }
          };
          observe();
          if (status) {
            observer = new MutationObserver(observe);
            observer.observe(status, { attributes: true, attributeFilter: ["data-state"] });
          }
        }
      }
    } catch {
      setState("viewer-access");
    }
    return () => {
      observer?.disconnect();
      onConnectionChange?.(null);
    };
  }, [loaded, attempt, src, onConnectionChange]);

  const failed = state !== "connecting" && state !== "ready" && state !== "page-loaded";
  return <>
    {state === "connecting" && <p role="status" className="native-viewer-connecting">Connecting…</p>}
    {failed && <div role="alert" className="native-task-message" data-native-viewer-failure={state}>
      <p>{state === "viewer-access" ? "Check Remote View sign-in or access. The embedded page could not be inspected."
        : state === "viewer-page" ? "The Remote View desktop page is unavailable. Reconnect to reload it."
        : "The Remote View desktop stream disconnected or did not connect. Reconnect to the selected desktop."}</p>
      {handoffUrl && state === "viewer-access" && <a href={handoffUrl} target="_blank" rel="noopener noreferrer">Open Remote View</a>}
      <button type="button" onClick={() => { setState("connecting"); setAttempt(value => value + 1); }}>Reconnect to desktop</button>
    </div>}
    <iframe data-native-viewer-state={state} data-desktop-id={desktopId} ref={frame} key={attempt} title="Native Remote View desktop" src={src} style={failed ? { display: "none" } : undefined}
      allow="microphone 'self'; clipboard-read; clipboard-write; fullscreen" allowFullScreen referrerPolicy="same-origin"
      onLoad={event => { if (event.currentTarget === frame.current) setLoaded({ attempt }); }} />
  </>;
}
