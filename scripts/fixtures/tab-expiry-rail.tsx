import React,{useState} from 'react';
import {createRoot} from 'react-dom/client';
import {CompactNativeWorkspace} from '@/components/compact-native-workspace';
import type {WorkspaceServiceTab} from '@/lib/service-workspaces';

const node={id:'browser:fixture',browserId:'fixture',label:'Fixture browser',live:true,relatedIds:{serviceSessionIds:[]}};
const now=Date.now();
const tabs:WorkspaceServiceTab[]=['Timed','Held one','Held two'].map((title,index)=>({
  id:'tab-'+index,browserId:'fixture',targetId:'target-'+index,sessionId:'session',ownerSessionId:'operator',managedTask:true,
  title,presence:{state:'live'},lifetime:index===0?{activityObservedAtMs:now-1000,deadlineAtMs:now+59000,inactivityMs:60000,holds:[{reason:'retention_claim',untilMs:now-2000}]}:{holdReason:'leave_open',canUseNormalExpiry:true},
}));
function Fixture(){
  const [revision,refresh]=useState(0);
  return <CompactNativeWorkspace tabs={[...tabs]} nodes={[node]} selection={{browserId:null,tabId:null}} userLabel="Expiry fixture" onRefresh={async()=>{refresh(i=>i+1);}} onLogout={()=>{}}><span data-revision={revision}>Viewer</span></CompactNativeWorkspace>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
