import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';
import { ManualBrowserLaunchDialog } from '../../packages/dashboard/src/components/manual-browser-launch-dialog';
import { WorkspaceLaunchRow } from '../../packages/dashboard/src/components/workspace-launch-row';
import { useWorkspaceLaunch } from '../../packages/dashboard/src/hooks/use-workspace-launch';
function Fixture() {
  const [open,setOpen]=useState(false);
  const [result,setResult]=useState('');
  const launch = useWorkspaceLaunch('operator', value=>setResult(JSON.stringify(value)));
  return <><button onClick={()=>setOpen(true)}>Open browser</button>
    <ManualBrowserLaunchDialog open={open} onOpenChange={setOpen} userLabel="operator" onLaunch={launch.start} onReturnTask={async value=>setResult(JSON.stringify(value))}/>
    {launch.row && <WorkspaceLaunchRow row={launch.row} retry={launch.retry} choose={()=>setOpen(true)} select={()=>setResult(JSON.stringify(launch.row?.result))}/>}
    <output id="opened">{result}</output></>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
