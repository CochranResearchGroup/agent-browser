"use client";
import {getReteachSelection,selectReteach,reteachChanged,type ReteachSelection} from '@/lib/taught-guide-selection';
import { useEffect, useRef, useState } from "react";
import { GraduationCap, Mic, MicOff, Square, RotateCw, Video } from "lucide-react";
import { TeachingMicrophoneError, teachingViewer, type TeachingDraft, type TeachingSelection } from "@/lib/native-teaching-capture";
import { requestSiteGuides } from "@/lib/workspace-siteguides";

type Phase = "idle" | "starting" | "microphone" | "recording" | "saving" | "save-failed" | "failed" | "saved";
type Session = { viewer: ReturnType<typeof teachingViewer>; draft: TeachingDraft; narrated: boolean };
const preference = "agent-browser.teach.narration";
function lastMode() { try { return localStorage.getItem(preference) !== "off"; } catch { return true; } }
function remember(narrated: boolean) { try { localStorage.setItem(preference, narrated ? "on" : "off"); } catch { /* optional preference */ } }

/** Mounted with the workspace, so a site tab switch or popup leaves Stop in reach. */
export function TeachDesktop({ target, findFrame }: { target: TeachingSelection | null; findFrame: () => HTMLIFrameElement | null }) {
  const [phase, setPhase] = useState<Phase>("idle");
  const [message, setMessage] = useState("");
  const [muted, setMuted] = useState(false);
  const [narrationPreferred, setNarrationPreferred] = useState(true);
  useEffect(() => setNarrationPreferred(lastMode()), []);
  const session = useRef<Session | null>(null);
  const busy = useRef(false);
  const [reteach,setReteach] = useState<ReteachSelection|null>(null);
  useEffect(() => {
    const reload = () => setReteach(getReteachSelection());
    reload(); window.addEventListener(reteachChanged,reload);
    return () => window.removeEventListener(reteachChanged,reload);
  }, []);
  let targetOrigin: string|null = null;
  try { if (target?.site) targetOrigin = new URL(target.site).origin; } catch {}
  const selectedReteach = reteach && (!targetOrigin || reteach.origin === targetOrigin) ? reteach : null;

  async function start(narrated: boolean, retry = false) {
    if (busy.current || (!retry && !target)) return;
    busy.current = true;
    setPhase("starting"); setMessage(""); setMuted(false);
    try {
      if (!retry || !session.current) {
        const selected = target!;
        const viewer = teachingViewer(findFrame(), selected);
        let site: string | null = null;
        if (selected.site) {
          try { const page = new URL(selected.site); if (["http:", "https:"].includes(page.protocol)) site = page.origin; }
          catch { /* Native windows can lack a page URL. */ }
        }
        const draft = await requestSiteGuides({operation:"begin_capture", draftId:crypto.randomUUID(), ...selected, site, ...(selectedReteach ? {priorGuideId:selectedReteach.guideId} : {}), slot:viewer.slot, generation:viewer.generation});
        session.current = { viewer, draft, narrated };
      }
      const current = session.current;
      current.narrated = narrated;
      await current.viewer.start(narrated, retry && narrated);
      remember(narrated); setNarrationPreferred(narrated);
      setPhase("recording");
      if (selectedReteach) selectReteach(null);
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "Recording could not start.");
      setPhase(error instanceof TeachingMicrophoneError ? "microphone" : "failed");
    } finally { busy.current = false; }
  }
  async function stop() {
    const current = session.current;
    if (!current || busy.current) return;
    busy.current = true; setPhase("saving"); setMessage("");
    try {
      const capture = await current.viewer.finish(current.narrated);
      await current.viewer.attach(current.draft, capture, requestSiteGuides);
      setPhase("saved");
    } catch (error) {
      setPhase("save-failed");
      setMessage(error instanceof Error ? error.message : "Could not save the recording.");
    } finally { busy.current = false; }
  }
  async function toggleMic() {
    const current = session.current;
    if (!current || busy.current) return;
    busy.current = true;
    try { await current.viewer.mute(!muted); setMuted(!muted); }
    catch (error) { setMessage(error instanceof Error ? error.message : "Microphone change failed."); }
    finally { busy.current = false; }
  }
  useEffect(() => {
    const current = session.current;
    if (phase !== "recording" || !current) return;
    const status = current.viewer.status;
    const update = () => {
      if (!current.viewer.active()) { void stop(); return; }
      if (status.title.toLowerCase().includes("gap")) setMessage(status.title);
    };
    const observer = new MutationObserver(update);
    observer.observe(status, { attributes: true, attributeFilter: ["title"] });
    return () => observer.disconnect();
  }, [phase]);

  return <div className="teach-desktop" data-teach-phase={phase}>
    {["idle","saved","failed"].includes(phase) && <button type="button" disabled={!target}
      aria-label={selectedReteach ? "Reteach " + selectedReteach.name : "Teach this site"} title={selectedReteach ? "Reteach " + selectedReteach.name : "Teach this site"} onClick={() => void start(lastMode())}><GraduationCap size={16} /></button>}
    {selectedReteach && phase === "idle" && <span>Reteach {selectedReteach.name} <button onClick={() => selectReteach(null)}>Cancel</button></span>}
    <span role="status" aria-live="polite">{phase === "starting" ? "Starting recording…" :
      phase === "recording" ? `Recording · Desktop ${session.current?.viewer.slot}` :
      phase === "saving" ? "Saving recording…" : phase === "saved" ? "Recording saved" : ""}</span>
    {phase === "recording" && <>
      {session.current?.narrated ? <button type="button" onClick={() => void toggleMic()} aria-pressed={muted}
        aria-label={muted ? "Unmute narration" : "Mute narration"} title={muted ? "Unmute narration" : "Mute narration"}>{muted ? <MicOff size={15} /> : <Mic size={15} />}</button>
        : <span>Screen only</span>}
      <button type="button" onClick={() => void stop()} aria-label="Stop teaching recording" title="Stop recording"><Square size={15} /></button>
    </>}
    {message && <span role="alert">{message}</span>}
    {phase === "microphone" && <>
      <button type="button" onClick={() => void start(true,true)}><Mic size={15} />Retry microphone</button>
      <button type="button" onClick={() => void start(false,true)}><Video size={15} />Record screen only</button>
    </>}
    {phase === "save-failed" && <button type="button" onClick={() => void stop()}><RotateCw size={15} />Retry saving</button>}
    {phase === "saved" && session.current?.narrated === false && <button type="button" disabled={!target}
      onClick={() => void start(true)}><Mic size={15} />Teach with narration</button>}
    {phase === "idle" && !narrationPreferred && <button type="button" disabled={!target} onClick={() => void start(true)}><Mic size={15} />Teach with narration</button>}
  </div>;
}
