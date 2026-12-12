'use client';

import {useRef,useState,type CSSProperties,type ReactNode} from 'react';
import {AppWindow, Check, ListChecks} from 'lucide-react';
import {Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle} from '@/components/ui/dialog';
import type {WorkspaceServiceTab} from '@/lib/service-workspaces';
import {tabDescription} from '@/lib/tab-description';

const reasons:Record<string,string>={
  leave_open:'Keep open is enabled for this tab.',
  perpetual:'This tab has no inactivity deadline.',
  pending_human:'Waiting for human use.',
  profile_operation:'A profile operation is holding this tab.',
  retention_claim:'An active task has requested retention.',
};

function remainingLabel(ms:number) {
  const seconds=Math.ceil(Math.max(0,ms)/1000);
  if (!seconds) return 'This tab is overdue for expiry.';
  if(seconds<60) return `This tab expires in ${seconds}s of inactivity.`;
  return `This tab expires in ${Math.ceil(seconds/60)} min of inactivity.`;
}

/** Read the owner snapshot only. CSS animates the strip between inventory updates. */
export function TabExpiryStatus({tab,children}:{tab:WorkspaceServiceTab;children:ReactNode}) {
  const [,setNow]=useState(0);
  const now=Date.now();
  const lifetime=tab.lifetime;
  const {inactivityMs,deadlineAtMs,activityObservedAtMs}=lifetime??{};
  const activeHold=lifetime?.holds?.find(hold=>hold.untilMs==null||hold.untilMs>now);
  const holdReason=lifetime?.holdReason??activeHold?.reason??(inactivityMs===null?'perpetual':null);
  const timed=!holdReason && typeof inactivityMs==='number' && inactivityMs>0 && typeof deadlineAtMs==='number' && typeof activityObservedAtMs==='number';
  const label=holdReason?(reasons[holdReason]??holdReason):timed?remainingLabel(deadlineAtMs-now):'Tab expiry has not been observed.';
  const duration=timed?Math.max(0,deadlineAtMs-now):0;
  const style=timed?{'--expiry-fraction':Math.min(1,duration/inactivityMs),animationDuration:duration+'ms'} as CSSProperties:undefined;
  const open=tab.presence?.state==='live';

  return <div className="tab-expiry-status" onFocusCapture={()=>setNow(Date.now())} onMouseEnter={()=>setNow(Date.now())}>
    {open&&<AppWindow size={12} aria-label="Open tab"/>}
    {children}
    <span role="tooltip" id={`tab-expiry-${tab.id}`}>{label}</span>
    {timed&&<i key={deadlineAtMs+':'+now} aria-hidden="true" className="tab-expiry-line" style={style}/>}
  </div>;
}

type Row = {tabId:string;browserId:string;sessionId:string;deadlineAtMs:number|null;overdue:boolean|null};
export function NormalExpiryDialog({tabs,initial,onClose,onRefresh}:{tabs:WorkspaceServiceTab[];initial:string[];onClose:()=>void;onRefresh:()=>Promise<void>}) {
  const [selected,setSelected]=useState(new Set(initial));
  const [preview,setPreview]=useState<Row[]|null>(null);
  const eligibilityUnknown = preview?.some(row => typeof row.overdue !== 'boolean') ?? false;
  const [message,setMessage]=useState('');
  const pending=useRef(false);
  const [busy,setBusy]=useState(false);
  const name=(id:string)=>{const tab=tabs.find(t=>t.id===id);return tab?tabDescription(tab):'Closed tab';};
  async function submit(operation:'preview'|'apply') {
    if(pending.current || !selected.size || (operation==='apply' && eligibilityUnknown))return;
    pending.current=true;setBusy(true);setMessage('');
    try{
      const response=await fetch('/api/dashboard/browser-launch',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({action:'normal_tab_expiry',operation,tabIds:[...selected],preview})});
      const result=await response.json();
      if(!response.ok || !result.success || !Array.isArray(result.data?.tabs)) throw Error(result.error||'Could not read tab expiry.');
      if(result.data.state==='applied'){await onRefresh();onClose();return;}
      setPreview(result.data.tabs);
      if(result.data.state==='preview_changed')setMessage('Expiry changed. Review the updated selection before applying.');
    }catch(e){setMessage(e instanceof Error?e.message:'Could not update tab expiry.');}
    finally{pending.current=false;setBusy(false);}
  }
  return <Dialog open onOpenChange={value=>{if(!value&&!busy)onClose();}}><DialogContent className="native-task-dialog">
    <DialogHeader><DialogTitle>Use normal expiry</DialogTitle><DialogDescription>Restore the inactivity timer for selected tabs. An overdue tab can close on the next reaper pass.</DialogDescription></DialogHeader>
    {preview?<ul aria-label="Expiry preview">{preview.map(row=><li key={row.tabId}><strong>{name(row.tabId)}</strong> · {row.overdue===null?'Eligibility not yet known':row.overdue?'Already overdue':'Within the inactivity window'}</li>)}</ul>:
      <fieldset disabled={busy}><legend>Select tabs</legend>{tabs.map(tab=><label key={tab.id}><input type="checkbox" checked={selected.has(tab.id)} onChange={event=>setSelected(previous=>{const next=new Set(previous);if(event.target.checked)next.add(tab.id);else next.delete(tab.id);return next;})}/>{tabDescription(tab)}</label>)}</fieldset>}
    {message&&<p role="status">{message}</p>}
    {eligibilityUnknown&&<p role="status">Expiry eligibility is unknown for part of this selection. Refresh the preview before applying.</p>}
    {eligibilityUnknown&&<button type="button" disabled={busy} onClick={()=>void submit('preview')}>Refresh preview</button>}
    {preview&&<button type="button" disabled={busy} onClick={()=>setPreview(null)}>Change selection</button>}
    <button type="button" disabled={busy||!selected.size||eligibilityUnknown} onClick={()=>void submit(preview?'apply':'preview')}>{preview?<Check size={16}/>:<ListChecks size={16}/>} {preview?'Apply to selected tabs':'Preview selected tabs'}</button>
  </DialogContent></Dialog>;
}
