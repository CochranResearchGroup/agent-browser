'use client';
import {useEffect,useRef,useState} from 'react';
import {RefreshCw} from 'lucide-react';
import type {BrowserBuildEvidence} from './browser-build-picker';
import {browserProductName, InstalledBrowserPicker} from './installed-browser-picker';
import {isImReceiptsGoogleProfile,requestImReceiptsBrowserView} from '@/lib/im-receipts-browser';
import {ImReceiptsTakeControl} from '@/components/im-receipts-take-control';
import {Dialog,DialogContent,DialogDescription,DialogHeader,DialogTitle} from '@/components/ui/dialog';
import {ManualBrowserLaunchRefusal,knownManualBuilds,rememberManualBuilds,loadManualBrowserCatalog,openManualBrowser,inspectManualBrowserLaunch,type ManualBrowserOpened,type ManualProfile} from '@/lib/manual-browser-launch';
const pendingKey='agent-browser-pending-manual-launch';
/** Consume the existing task owner; a launch receipt is not Native visibility proof. */
export function ManualBrowserLaunchDialog({open,onOpenChange,initialProfileId,userLabel,onOpened,onReturnTask,onCopyProfile}:{open:boolean;initialProfileId?:string;onOpenChange:(open:boolean)=>void;userLabel:string;onOpened:(result:ManualBrowserOpened)=>Promise<void>;onReturnTask?:(profile:ManualProfile)=>Promise<void>;onCopyProfile?:(profile:ManualProfile)=>void}){
 const [builds,setBuilds]=useState<BrowserBuildEvidence[]>([]),[profiles,setProfiles]=useState<ManualProfile[]>([]);
 const [loading,setLoading]=useState(false),[profilesLoading,setProfilesLoading]=useState(false);
 const [error,setError]=useState(''),[profileError,setProfileError]=useState(''),[inventoryError,setInventoryError]=useState(''),[busy,setBusy]=useState(false);
 const [kind,setKind]=useState<'disposable'|'persistent'|'existing'>('disposable'),[mode,setMode]=useState<'cdp'|'cdp_free'>('cdp_free'),[profileId,setProfileId]=useState(''),[name,setName]=useState(''),[url,setUrl]=useState(''),[search,setSearch]=useState(''),[buildId,setBuildId]=useState(''),[unknown,setUnknown]=useState(false),[confirmBuild,setConfirmBuild]=useState(false);
 const [controlPending,setControlPending]=useState(false);
 const [keepOpen,setKeepOpen]=useState(false);
 const interactionBusy=busy||controlPending;
 const [unenrolledProfile,setUnenrolledProfile]=useState<string>();
 const operation=useRef(''),pending=useRef(false),generation=useRef(0);
 const load=()=>{
   const version=++generation.current;
   setLoading(true);
   setProfilesLoading(true);
   setInventoryError('');
   setProfileError('');
   void loadManualBrowserCatalog('builds').then(c=>{
     if(version!==generation.current)return;
     rememberManualBuilds(c.builds);
     setBuilds(c.builds);
     setBuildId(id=>c.builds.some(b=>b.id===id)?id:c.builds[0]?.id??'');
   }).catch(()=>{if(version===generation.current)setInventoryError('Installed browsers could not be refreshed. Use a listed browser or refresh choices.')})
     .finally(()=>{if(version===generation.current)setLoading(false)});
   void loadManualBrowserCatalog('profiles').then(c=>{
     if(version===generation.current)setProfiles(c.profiles);
   }).catch(()=>{if(version===generation.current)setProfileError('Saved profiles could not be loaded. Refresh to try again.')})
     .finally(()=>{if(version===generation.current)setProfilesLoading(false)});
 };
 useEffect(()=>{if(open){
   const known=knownManualBuilds();
   setKeepOpen(false);setBuilds(known);setBuildId(known[0]?.id??'');setProfiles([]);setError('');
   operation.current=sessionStorage.getItem(pendingKey)||crypto.randomUUID();setUnknown(!!sessionStorage.getItem(pendingKey));setKind(initialProfileId?'existing':'disposable');setMode('cdp_free');setProfileId(initialProfileId||'');setName('');setUrl('');setSearch('');setConfirmBuild(false);setUnenrolledProfile(undefined);load()
 }return()=>{generation.current++}},[open,initialProfileId]);
 const build=builds.find(b=>b.id===buildId),selected=profiles.find(p=>p.id===profileId);
 const conflictsWith=(choice?:BrowserBuildEvidence)=>kind==='existing'&&selected&&selected.activeTaskCount>0&&(!selected.canShareTabs||selected.mode!==mode||(selected.family&&choice?.family&&selected.family!==choice.family)||(selected.version&&choice?.version&&selected.version!==choice.version));
 const conflict=conflictsWith(build);
 const appProfile = kind === 'existing' && selected && selected.id !== unenrolledProfile &&
   isImReceiptsGoogleProfile(selected.id) ? selected.id : null;
 const canOpen=(choice?:BrowserBuildEvidence)=>choice?.available && !conflictsWith(choice) &&
   (kind !== 'persistent' || !!name.trim()) &&
   (kind !== 'existing' || !!selected && (selected.activeTaskCount > 0 || selected.buildId === choice.id || (confirmBuild && choice.id === buildId)));
 const submit = async (choice?: BrowserBuildEvidence) => {
   if (pending.current || controlPending || unknown) return;
   const manualReady = canOpen(choice);
   if (choice && choice.id !== buildId) {setBuildId(choice.id);setConfirmBuild(false);}
   if (!appProfile && !manualReady) return;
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
     if (!choice || !manualReady) return;
     sessionStorage.setItem(pendingKey, operation.current);
     try {
       const result = await openManualBrowser({
         operationId: operation.current,
         profileMode: kind,
         ...(kind === 'existing' ? {profileId} : kind === 'persistent' ? {profileName: name.trim()} : {}),
         mode,
         url: url.trim() || 'about:blank',
         leaveOpen: keepOpen,
         confirmProfileBuildChange: confirmBuild && choice.id === buildId,
         buildSelection: choice.selection,
       });
       await onOpened(result);
       sessionStorage.removeItem(pendingKey);
       onOpenChange(false);
     } catch (error) {
       if (error instanceof ManualBrowserLaunchRefusal) {
         sessionStorage.removeItem(pendingKey);
         operation.current = crypto.randomUUID();
         setUnknown(false);
         if (error.buildUnavailable) {
           setError(`${browserProductName(choice)} ${choice.version ?? ''} is no longer available at the selected build. Choose an installed build below.`);
           const remaining=builds.filter(b=>b.id!==choice.id);
           rememberManualBuilds(remaining);
           setBuilds(remaining);
           load();
         } else {setError(error.message);}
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
 return <Dialog open={open} onOpenChange={value=>{if(!interactionBusy)onOpenChange(value)}}><DialogContent className="native-task-dialog"><DialogHeader><DialogTitle>Open browser</DialogTitle><DialogDescription>Choose profile and connection settings, then select an installed browser.</DialogDescription></DialogHeader><div className="manual-browser-launch">
 {error&&<p role="alert">{error}</p>}
 <label>Profile kind<select aria-label="Profile kind" value={kind} disabled={interactionBusy||unknown} onChange={e=>setKind(e.target.value as typeof kind)}><option value="disposable">Disposable</option><option value="existing">Use existing</option><option value="persistent">New durable</option></select></label>
 {kind==='persistent'&&<label>Profile name<input aria-label="Profile name" value={name} onChange={e=>setName(e.target.value)} disabled={interactionBusy||unknown}/></label>}
 {kind==='existing'&&<>{profilesLoading&&<p role="status">Loading saved profiles…</p>}{profileError&&<p role="alert">{profileError}</p>}<label>Search profiles<input aria-label="Search profiles" value={search} onChange={e=>setSearch(e.target.value)} disabled={interactionBusy}/></label><div role="region" aria-label="Existing profiles">{profiles.filter(p=>[p.name,...(p.accountLabels||[])].join(' ').toLowerCase().includes(search.toLowerCase())).map(p=><button type="button" key={p.id} aria-label={'Select '+p.name} data-profile-id={p.id} aria-pressed={profileId===p.id} disabled={interactionBusy||unknown} onClick={()=>{setProfileId(p.id);setConfirmBuild(false)}}>{p.name} · {p.family||'Build unverified'} {p.version||''} {p.family?'(configured build)':''} · {p.mode==='cdp'?'CDP enabled':p.mode==='cdp_free'?'CDP-free':'Mode unverified'} · {p.activeTaskCount?'In use':'Available'}<small>{p.accountLabels?.join(', ')||'No known account labels'}</small></button>)}</div>{selected&&<p>Selected: {selected.name}. Account authentication is verified separately.</p>}</>}
 <label>Connection mode<select aria-label="Connection mode" value={mode} disabled={interactionBusy||unknown} onChange={e=>setMode(e.target.value as typeof mode)}><option value="cdp_free">CDP-free</option><option value="cdp">CDP enabled</option></select></label>
 {conflict&&<div role="status"><p>{selected?.canShareTabs?'This profile is already open with another browser mode or build. Choose explicitly before launching.':'This CDP-free browser exposes one owned window. Return to its current task or choose another profile; independent tab creation is unavailable.'}</p>{selected&&onReturnTask&&selected.taskId&&selected.tabId&&selected.browserId&&<button type="button" disabled={interactionBusy||unknown} onClick={async()=>{setBusy(true);try{await onReturnTask(selected);onOpenChange(false)}catch{setError('The current task could not be selected. Refresh choices.')}finally{setBusy(false)}}}>Return to current task</button>}{selected&&onCopyProfile&&<button type="button" disabled={interactionBusy||unknown} onClick={()=>{onCopyProfile(selected);onOpenChange(false)}}>Duplicate and test in Profile Lab</button>}{selected?.mode&&<button type="button" disabled={interactionBusy||unknown} onClick={()=>{setMode(selected.mode!);const current=builds.find(b=>b.available&&(b.id===selected.buildId||(b.family===selected.family&&b.version===selected.version)));if(current)setBuildId(current.id)}}>Use current browser mode</button>}</div>}
 {kind==='existing'&&selected&&selected.activeTaskCount===0&&selected.buildId!==buildId&&<label><input type="checkbox" checked={confirmBuild} disabled={interactionBusy||unknown} onChange={e=>setConfirmBuild(e.target.checked)}/>Use this build with the original profile. It may migrate data or require sign-in. Duplicate and test in Profile Lab to preserve the original.</label>}
 <label><input type="checkbox" checked={keepOpen} disabled={interactionBusy||unknown} onChange={event=>setKeepOpen(event.target.checked)}/>Keep open after inactivity</label>
 <label>Starting URL (optional)<input aria-label="Starting URL" placeholder="about:blank" value={url} onChange={e=>setUrl(e.target.value)} disabled={interactionBusy||unknown}/></label>
 <p>{kind==='disposable'?'Temporary data becomes eligible for cleanup after closure and reference release.':'Durable profile data remains available after the session closes.'}</p>
 {!appProfile && <InstalledBrowserPicker builds={builds} disabled={choice=>Boolean(interactionBusy || unknown || (kind==='existing'&&!selected) || (kind==='persistent'&&!name.trim()) || (choice.id===buildId && conflictsWith(choice)))} onChoose={choice=>void submit(choice)}/>}
 {loading&&builds.length===0&&<p role="status">Finding installed browsers…</p>}
 {!loading&&!inventoryError&&builds.length===0&&<p role="status">No installed browser was found.</p>}
 {inventoryError&&<p role="alert">{inventoryError}</p>}
 <div className="manual-browser-actions"><button type="button" aria-label="Refresh choices" title="Refresh installed browsers and saved profiles" disabled={interactionBusy||loading} onClick={load}><RefreshCw size={16} aria-hidden="true"/></button>{unknown&&<button type="button" disabled={interactionBusy} onClick={()=>void inspect()}>Inspect original launch</button>}{appProfile && <><button type="button" disabled={interactionBusy||unknown} onClick={()=>void submit(build)}>Open enrolled browser</button><ImReceiptsTakeControl key={appProfile} profileId={appProfile} disabled={busy||unknown} onPendingChange={setControlPending}/></>}</div>
 </div></DialogContent></Dialog>;
}
