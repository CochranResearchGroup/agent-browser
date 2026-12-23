'use client';
import {useRef, useState} from 'react';
import {ArrowUp, FileSearch, Folder, FolderOpen, Search} from 'lucide-react';
import type {BrowserBuildEvidence} from './browser-build-picker';
import {BrowserBrandIcon, browserProductName} from './installed-browser-picker';

type Directory = {directory:string; parent:string|null; entries:{name:string; path:string; directory:boolean}[]};

/** The dashboard server and operator may use different filesystems. */
export function CustomBrowserPicker({onChoose, disabled=false, actionLabel='Use browser'}:{
  onChoose:(build:BrowserBuildEvidence)=>void; disabled?:boolean; actionLabel?:string;
}) {
  const [path,setPath]=useState('');
  const [folder,setFolder]=useState<Directory>();
  const [build,setBuild]=useState<BrowserBuildEvidence>();
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const generation=useRef(0);
  async function read(value:string, browse:boolean) {
    const request=++generation.current;
    setBusy(true); setError(''); setBuild(undefined); setPath(value);
    try {
      const response=await fetch('/api/dashboard/browser-launch',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({action:browse?'browse_build_directory':'inspect_build_path',path:value}),signal:AbortSignal.timeout(15000)});
      const result=await response.json();
      if(!response.ok || !result.success) throw Error(result.error || 'Could not read the browser host.');
      if(request!==generation.current)return;
      if(browse)setFolder(result.data);
      else setBuild(result.data.build);
    } catch(e) {if(request===generation.current)setError(e instanceof Error?e.message:'Could not read the browser host.');}
    finally {if(request===generation.current)setBusy(false);}
  }
  return <details className="custom-browser-picker"><summary><FolderOpen size={16}/>Custom browser</summary>
    <label>Path on browser host<input value={path} onChange={e=>{++generation.current;setPath(e.target.value);setBuild(undefined);setBusy(false);setError('');}} placeholder="/opt/google/chrome/chrome"/></label>
    <div className="build-actions"><button type="button" disabled={!path.trim()||disabled} onClick={()=>void read(path.trim(),false)}><Search size={15}/>Inspect executable</button>
      {['/opt','/usr/bin','/usr/local/bin'].map(dir=><button type="button" key={dir} disabled={disabled} onClick={()=>void read(dir,true)}><Folder size={15}/>{dir}</button>)}</div>
    {folder&&<div role="region" aria-label="Browser host files" className="host-browser-files">
      <strong>{folder.directory}</strong>
      {folder.parent&&<button type="button" onClick={()=>void read(folder.parent!,true)}><ArrowUp size={14}/>Parent folder</button>}
      {folder.entries.map(e=><button type="button" key={e.path} onClick={()=>void read(e.path,e.directory)}>{e.directory?<Folder size={15}/>:<FileSearch size={15}/>} {e.name}</button>)}
    </div>}
    {busy&&<p role="status">Reading browser host…</p>}{error&&<p role="alert">{error}</p>}
    {build&&<button type="button" disabled={disabled} onClick={()=>onChoose(build)}><BrowserBrandIcon build={build}/>{actionLabel}: {browserProductName(build)} {build.version}</button>}
  </details>;
}
