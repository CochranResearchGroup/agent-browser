"use client";
import {inspectDashboardBrowserOperation} from "@/lib/browser-operation-readback";
import {dashboardResponseFailureError,responseFailureMetadata} from "@/lib/response-failure";
import {reportDashboardComponentFailure} from "@/lib/failure-observation";

import {RefreshCw} from 'lucide-react';
import {BrowserBrandIcon, browserProductName} from './installed-browser-picker';
import {CustomBrowserPicker} from './custom-browser-picker';
import { useCallback, useEffect, useRef, useState } from "react";

export type BrowserBuildChoice = { buildId: string; expectedSha256: string; executablePath?: string };
export type BrowserBuildEvidence = {
  id: string; name?: string; family?: string; product?: string; version?: string; available: boolean; nativeBinary?: boolean;
  selection: BrowserBuildChoice; compatibility?: { versionRelation?: string; familyRelation?: string };
};
export type BrowserBuildInspection = {
  schemaVersion: string; profileId: string; profileName?: string; profileDataVersion?: string;
  nextLaunchMode: "cdp" | "cdp_free"; nextLaunchBuild?: BrowserBuildEvidence;
  runningBuilds?: BrowserBuildEvidence[]; availableBuilds: BrowserBuildEvidence[]; currentSelectionOperationId?: string;
  activeTasks: { id: string; name: string; browserId?: string; tabLabels?:string[]; tabCount?: number; processEvidence?: string }[]; activeOperationId?: string;
};

/** Discovery reads evidence only. A choice never asserts storage or credential portability. */
export function BrowserBuildPicker({ profileId, onChoose, onInspect }: {
  profileId: string; onChoose: (build: BrowserBuildEvidence | null) => void;
  onInspect?: (inspection: BrowserBuildInspection | null) => void;
}) {
  const [inspection, setInspection] = useState<BrowserBuildInspection | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState("");
  const [custom,setCustom] = useState<BrowserBuildEvidence | null>(null);
  const version = useRef(0);
  const callbacks = useRef({ onChoose, onInspect }); callbacks.current = { onChoose, onInspect };
  const inspect = useCallback(async () => {
    const current = ++version.current;
    setBusy(true); setError(null); setInspection(null); setSelected("");
    callbacks.current.onChoose(null); callbacks.current.onInspect?.(null);
    try {
      const response = await inspectDashboardBrowserOperation({action:"browser_session_build_select",profileId});
      const reply = await response.json();
      if ((!response.ok || reply.success !== true || reply.data?.schemaVersion !== "agent-browser.build-selection.v1" || reply.data.profileId !== profileId || !Array.isArray(reply.data.availableBuilds) || !Array.isArray(reply.data.activeTasks)) || responseFailureMetadata(reply)) throw dashboardResponseFailureError(reply,"dashboard_build_evidence_unavailable",{source:"packages/dashboard/src/components/browser-build-picker.tsx",owningFunction:"BrowserBuildPicker",...{profileId}});
      if (current !== version.current) return;
      setInspection(reply.data); setCustom(null); callbacks.current.onInspect?.(reply.data);
    } catch (error) {void reportDashboardComponentFailure(error,"browser-build-picker.tsx"); if (current === version.current) setError(error instanceof Error ? error.message : "Build evidence could not be read."); }
    finally { if (current === version.current) setBusy(false); }
  }, [profileId]);
  useEffect(() => { void inspect(); return () => { version.current += 1; }; }, [inspect]);
  function choose(build:BrowserBuildEvidence) {
    setSelected(build.id);
    callbacks.current.onChoose(build);
  }
  const absent = inspection?.activeTasks.filter(task => task.processEvidence === 'original_process_absent').length ?? 0;
  const running=inspection?.runningBuilds??[];
  const current=running[0]??inspection?.nextLaunchBuild;
  const rows=(inspection?.availableBuilds ?? []).filter(row=>row.available && row.nativeBinary!==false && row.selection?.expectedSha256);
  const target=custom?.id===selected?custom:rows.find(row=>row.id===selected);
  const relation=target?.compatibility?.versionRelation;
  return <section className="profile-build-picker">
    {busy && <p role="status">Reading browser builds…</p>}
    {error && <p role="alert">{error}</p>}
    <div role="region" aria-label="Available browser builds" className="installed-build-options">
      {rows.map(build=><label key={build.id}><input type="radio" name={`browser-build-${profileId}`} aria-label={`${build.name ?? "Browser"} ${build.version ?? "Unverified version"}`} checked={selected===build.id} onChange={()=>choose(build)}/><BrowserBrandIcon build={build}/><span>{browserProductName(build)} <small>{build.version ?? "Version unknown"}</small></span></label>)}
    </div>
    <CustomBrowserPicker disabled={busy} onChoose={build=>{setCustom(build);choose(build);}}/>
    <button type="button" aria-label="Refresh browser builds" title="Refresh browser builds" disabled={busy} onClick={()=>void inspect()}><RefreshCw size={16}/></button>
    {inspection&&<><div className="build-comparison" role="group" aria-label="Build comparison">
      {[{title:running.length?'Running build':'Current configured build',rows:running.length?running:current?[current]:[]},{title:'Selected build',rows:target?[target]:[]}].map(({title,rows:builds})=>{
        return <div key={title}><small>{title}</small>{builds.length?builds.map(row=><span key={row.id}><BrowserBrandIcon build={row}/> <strong>{browserProductName(row)}</strong> {row.version??'Version unknown'}</span>):<span>{title==='Selected build'?'Choose a browser':'Unknown'}</span>}</div>;
      })}
    </div>
    {target&&target.id!==current?.id&&<p role="status">{relation==='older_major'?'This older browser may be unable to read this profile.':relation==='newer_major'?'This newer browser may migrate the profile.':'Using the original profile may change its data or require signing in again.'} Testing a copy preserves the original data. Switching back does not restore profile bytes.</p>}
    <p>{inspection.activeTasks.length===0?'No retained tasks were found.':`Relaunch may affect ${inspection.activeTasks.length} retained task(s).${inspection.activeTasks.every(task=>typeof task.tabCount==='number')?' Recorded tabs: '+inspection.activeTasks.reduce((n,t)=>n+(t.tabCount??0),0)+'.':''} Live tabs have not been verified.`}</p>
    {absent > 0 && <p>Original browser process absent for {absent} retained {absent === 1 ? 'task' : 'tasks'}.</p>}
    {inspection.activeTasks.some(t=>t.tabLabels?.length)&&<ul aria-label="Recorded tabs">{inspection.activeTasks.flatMap(t=>(t.tabLabels??[]).map((label,index)=><li key={t.id+index}>{label}</li>))}</ul>}
    </>}
  </section>;
}
