'use client';
import {useEffect,useRef,useState} from 'react';
import {isImReceiptsGoogleProfile,requestImReceiptsBrowserView} from '@/lib/im-receipts-browser';
import {ImReceiptsTakeControl} from '@/components/im-receipts-take-control';
import {Dialog,DialogContent,DialogDescription,DialogHeader,DialogTitle} from '@/components/ui/dialog';
import {ManualBrowserLaunchRefusal,loadManualBrowserCatalog,openManualBrowser,inspectManualBrowserLaunch,type ManualBrowserCatalog,type ManualBrowserOpened,type ManualProfile} from '@/lib/manual-browser-launch';
const pendingKey='agent-browser-pending-manual-launch';
/** Consume the existing task owner; a launch receipt is not Native visibility proof. */
export function ManualBrowserLaunchDialog({open,onOpenChange,initialProfileId,userLabel,onOpened,onReturnTask,onCopyProfile}:{open:boolean;initialProfileId?:string;onOpenChange:(open:boolean)=>void;userLabel:string;onOpened:(result:ManualBrowserOpened)=>Promise<void>;onReturnTask?:(profile:ManualProfile)=>Promise<void>;onCopyProfile?:(profile:ManualProfile)=>void}){
 const [catalog,setCatalog]=useState<ManualBrowserCatalog|null>(null),[loading,setLoading]=useState(false),[error,setError]=useState(''),[busy,setBusy]=useState(false);
 const [kind,setKind]=useState<'disposable'|'persistent'|'existing'>('disposable'),[mode,setMode]=useState<'cdp'|'cdp_free'>('cdp_free'),[profileId,setProfileId]=useState(''),[name,setName]=useState(''),[url,setUrl]=useState(''),[search,setSearch]=useState(''),[buildId,setBuildId]=useState(''),[unknown,setUnknown]=useState(false),[confirmBuild,setConfirmBuild]=useState(false);
 const [controlPending,setControlPending]=useState(false);
 const [keepOpen,setKeepOpen]=useState(false);
 const interactionBusy=busy||controlPending;
 const [unenrolledProfile,setUnenrolledProfile]=useState<string>();
 const operation=useRef(''),pending=useRef(false),generation=useRef(0);
 const load=async()=>{const version=++generation.current;setLoading(true);setError('');try{const c=await loadManualBrowserCatalog();if(version!==generation.current)return;setCatalog(c);setBuildId(c.builds.find(b=>b.available&&b.nativeBinary!==false&&b.selection?.expectedSha256)?.id||'')}catch{if(version===generation.current)setError('Browser choices could not be read. Refresh before launching.')}finally{if(version===generation.current)setLoading(false)}};
 useEffect(()=>{if(open){operation.current=sessionStorage.getItem(pendingKey)||crypto.randomUUID();setUnknown(!!sessionStorage.getItem(pendingKey));setKeepOpen(false);setKind(initialProfileId?'existing':'disposable');setMode('cdp_free');setProfileId(initialProfileId||'');setName('');setUrl('');setSearch('');setConfirmBuild(false);setUnenrolledProfile(undefined);void load()}return()=>{generation.current++}},[open,initialProfileId]);
 const build=catalog?.builds.find(b=>b.id===buildId),selected=catalog?.profiles.find(p=>p.id===profileId);
 const conflict=kind==='existing'&&selected&&selected.activeTaskCount>0&&(!selected.canShareTabs||selected.mode!==mode||(selected.family&&build?.family&&selected.family!==build.family)||(selected.version&&build?.version&&selected.version!==build.version));
 const appProfile = kind === 'existing' && selected && selected.id !== unenrolledProfile &&
   isImReceiptsGoogleProfile(selected.id) ? selected.id : null;
 const manualReady = build?.available && !conflict &&
   (kind !== 'persistent' || !!name.trim()) &&
   (kind !== 'existing' || !!selected && (selected.activeTaskCount > 0 || selected.buildId === buildId || confirmBuild));
 const submit = async () => {
   if (pending.current || controlPending || unknown || loading || (!appProfile && !manualReady)) return;
   pending.current = true;
   setBusy(true);
   setError('');
   try {
     if (appProfile) {
       try {
         const viewer = await requestImReceiptsBrowserView(appProfile);
         if (viewer) {
           window.location.assign(viewer);
           return;
         }
         setUnenrolledProfile(appProfile);
         if (!manualReady) {
           setError('Choose an available browser and confirm the profile build before opening.');
           return;
         }
       } catch (error) {
         setError(error instanceof Error ? error.message : 'Could not open the selected browser.');
         return;
       }
     }
     if (!build || !manualReady) return;
     sessionStorage.setItem(pendingKey, operation.current);
     try {
       const result = await openManualBrowser({
         operationId: operation.current,
         profileMode: kind,
         ...(kind === 'existing' ? {profileId} : kind === 'persistent' ? {profileName: name.trim()} : {}),
         mode,
         url: url.trim() || 'about:blank',
         leaveOpen: keepOpen,
         confirmProfileBuildChange: confirmBuild,
         buildSelection: build.selection,
       });
       await onOpened(result);
       sessionStorage.removeItem(pendingKey);
       onOpenChange(false);
     } catch (error) {
       if (error instanceof ManualBrowserLaunchRefusal) {
         sessionStorage.removeItem(pendingKey);
         operation.current = crypto.randomUUID();
         setUnknown(false);
         setError(error.message);
       } else {
         setUnknown(true);
         setError('The launch result is not confirmed. Inspect the original launch before creating another.');
       }
     }
   } finally {
     pending.current = false;
     setBusy(false);
   }
 };
 const inspect=async()=>{if(pending.current||controlPending)return;pending.current=true;setBusy(true);setError('');try{const result=await inspectManualBrowserLaunch(operation.current);await onOpened(result);sessionStorage.removeItem(pendingKey);setUnknown(false);onOpenChange(false)}catch{setError('The original launch is not yet confirmed. Its operation is retained; refresh or inspect again.')}finally{pending.current=false;setBusy(false)}};
 return <Dialog open={open} onOpenChange={value=>{if(!interactionBusy)onOpenChange(value)}}><DialogContent className="native-task-dialog"><DialogHeader><DialogTitle>Open browser</DialogTitle><DialogDescription>Choose browser data and connection mode. Manual sessions stay open until explicitly closed.</DialogDescription></DialogHeader><div className="manual-browser-launch">
 <p>Operator: {userLabel}. Browser/account labels are descriptive and do not verify site login.</p>{loading&&<p role="status">Reading browser choices…</p>}{error&&<p role="alert">{error}</p>}
 <label>Browser<select aria-label="Browser family" value={build?.family||''} disabled={interactionBusy||loading||unknown} onChange={e=>{const next=catalog?.builds.find(b=>b.family===e.target.value&&b.available&&b.nativeBinary!==false);if(next)setBuildId(next.id);setConfirmBuild(false)}}>{[...new Set(catalog?.builds.map(b=>b.family).filter(Boolean))].map(family=><option key={family} value={family}>{family==='chrome'?'Chrome':'Chromium'}</option>)}</select></label>
 <p>{build?.version||'Version unverified'} · {catalog?.builds.find(b=>b.family===build?.family&&b.available)?.id===buildId?'Recommended installed build':'Exact installed build'}. Existing profile compatibility and authentication require separate evidence.</p>
 <details><summary>Exact build and version</summary><label>Browser build<select aria-label="Browser build" value={buildId} onChange={e=>{setBuildId(e.target.value);setConfirmBuild(false)}} disabled={interactionBusy||loading||unknown}>{catalog?.builds.filter(b=>b.family===build?.family).map(b=><option key={b.id} value={b.id} disabled={!b.available||b.nativeBinary===false||!b.selection?.expectedSha256}>{b.name||b.family||'Browser'} {b.version||'Unverified version'}</option>)}</select></label><p>Selected fingerprint: {build?.selection.expectedSha256||'unavailable'}</p></details>
 <label>Profile kind<select aria-label="Profile kind" value={kind} disabled={interactionBusy||unknown} onChange={e=>setKind(e.target.value as typeof kind)}><option value="disposable">Disposable</option><option value="existing">Use existing</option><option value="persistent">New durable</option></select></label>
 {kind==='persistent'&&<label>Profile name<input aria-label="Profile name" value={name} onChange={e=>setName(e.target.value)} disabled={interactionBusy||unknown}/></label>}
 {kind==='existing'&&<><label>Search profiles<input aria-label="Search profiles" value={search} onChange={e=>setSearch(e.target.value)} disabled={interactionBusy}/></label><div role="region" aria-label="Existing profiles">{catalog?.profiles.filter(p=>[p.name,...(p.accountLabels||[])].join(' ').toLowerCase().includes(search.toLowerCase())).map(p=><button type="button" key={p.id} aria-label={'Select '+p.name} data-profile-id={p.id} aria-pressed={profileId===p.id} disabled={interactionBusy||unknown} onClick={()=>{setProfileId(p.id);setConfirmBuild(false)}}>{p.name} · {p.family||'Build unverified'} {p.version||''} {p.family?'(configured build)':''} · {p.mode==='cdp'?'Connected':p.mode==='cdp_free'?'CDP-free':'Mode unverified'} · {p.activeTaskCount?'In use':'Available'}<small>{p.accountLabels?.join(', ')||'No known account labels'}</small></button>)}</div>{selected&&<p>Selected: {selected.name}. Account authentication is verified separately.</p>}</>}
 <label>Connection mode<select aria-label="Connection mode" value={mode} disabled={interactionBusy||unknown} onChange={e=>setMode(e.target.value as typeof mode)}><option value="cdp_free">CDP-free</option><option value="cdp">Automation connected</option></select></label>
 {conflict&&<div role="status"><p>{selected?.canShareTabs?'This profile is already open with another browser mode or build. Choose explicitly before launching.':'This CDP-free browser exposes one owned window. Return to its current task or choose another profile; independent tab creation is unavailable.'}</p>{selected&&onReturnTask&&selected.taskId&&selected.tabId&&selected.browserId&&<button type="button" disabled={interactionBusy||unknown} onClick={async()=>{setBusy(true);try{await onReturnTask(selected);onOpenChange(false)}catch{setError('The current task could not be selected. Refresh choices.')}finally{setBusy(false)}}}>Return to current task</button>}{selected&&onCopyProfile&&<button type="button" disabled={interactionBusy||unknown} onClick={()=>{onCopyProfile(selected);onOpenChange(false)}}>Duplicate and test in Profile Lab</button>}{selected?.mode&&<button type="button" disabled={interactionBusy||unknown} onClick={()=>{setMode(selected.mode!);const current=catalog?.builds.find(b=>b.available&&(b.id===selected.buildId||(b.family===selected.family&&b.version===selected.version)));if(current)setBuildId(current.id)}}>Use current browser mode</button>}</div>}
 {kind==='existing'&&selected&&selected.activeTaskCount===0&&selected.buildId!==buildId&&<label><input type="checkbox" checked={confirmBuild} disabled={interactionBusy||unknown} onChange={e=>setConfirmBuild(e.target.checked)}/>Use this build with the original profile. It may migrate data or require sign-in. Duplicate and test in Profile Lab to preserve the original.</label>}
 <label><input type="checkbox" checked={keepOpen} disabled={interactionBusy||unknown} onChange={event=>setKeepOpen(event.target.checked)}/>Keep open after inactivity</label>
 <label>Starting URL (optional)<input aria-label="Starting URL" placeholder="about:blank" value={url} onChange={e=>setUrl(e.target.value)} disabled={interactionBusy||unknown}/></label>
 <p>{kind==='disposable'?'Temporary data becomes eligible for cleanup after closure and reference release.':'Durable profile data remains available after the session closes.'}</p>
 <div className="manual-browser-actions"><button type="button" disabled={interactionBusy||loading} onClick={()=>void load()}>Refresh choices</button>{unknown&&<button type="button" disabled={interactionBusy} onClick={()=>void inspect()}>Inspect original launch</button>}<button type="button" disabled={interactionBusy || loading || unknown || (!appProfile && !manualReady)} onClick={()=>void submit()}>{busy?'Working…':'Open browser'}</button>{appProfile && <ImReceiptsTakeControl key={appProfile} profileId={appProfile} disabled={busy||loading||unknown} onPendingChange={setControlPending}/>}</div>
 </div></DialogContent></Dialog>;
}
