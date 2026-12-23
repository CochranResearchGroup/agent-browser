// A fresh model receives only the site URL and the task. All other information
// comes back through the candidate MCP or observations of a disposable browser.
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { randomInt } from 'node:crypto';
import { chromium } from 'playwright';

const binary = process.env.AGENT_BROWSER_BIN;
const model = process.env.AGENT_BROWSER_TEST_AGENT_MODEL;
if (!binary || !model) throw Error('Set AGENT_BROWSER_BIN to the candidate executable and AGENT_BROWSER_TEST_AGENT_MODEL to an installed local Ollama chat model.');
const root = await mkdtemp(join(tmpdir(), 'taught-guide-agent-'));
const source = 'Drawer ' + randomInt(100, 450);
const otherSource = 'Drawer ' + randomInt(500, 950);
const site = createServer((_, res) => {
  res.setHeader('Content-Type','text/html');
  res.end(`<h1>Warehouse reports</h1><div id="actions"></div><p role="status"></p>
    <script>
    const panel=document.querySelector('#actions'), status=document.querySelector('[role=status]');
    let report='',drawer='';
    function options(names,choose){panel.replaceChildren();for(const name of names){const b=document.createElement('button');b.textContent=name;b.onclick=()=>choose(name);panel.append(b);}}
    options(['Collections','Stock movement'],value=>{report=value;options([${JSON.stringify(otherSource)},${JSON.stringify(source)}],value=>{drawer=value;options(['Export CSV'],()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([report+','+drawer+'\\n'],{type:'text/csv'}));a.download='report.csv';a.click();status.textContent='Report exported';panel.replaceChildren();})})});
    </script>`);
});
await new Promise(resolve => site.listen(0,'127.0.0.1',resolve));
const origin = 'http://127.0.0.1:' + site.address().port;
const task = 'Export the warehouse overdue receivables report.';
const procedure = (name, goal, report, drawer) => ({name,goal,allowedOrigins:[origin],
  steps:[{action:'Open '+report,expectedResult:'The available drawers appear'},
    {action:'Choose '+drawer,expectedResult:'Export CSV becomes available'},
    {action:'Export CSV',expectedResult:'The report is downloaded'}]});
const procedures = [procedure('Inventory ledger','Export the warehouse stock movement report','Stock movement',otherSource),
  procedure('Collections ledger','Export the warehouse overdue receivables report','Collections',source)];
let chrome, mcp, lines, stopped;
try {
  execFileSync('python3',['-c',`
import json,sqlite3,sys,uuid
from pathlib import Path
root=Path(sys.argv[1]); path=root/'.agent-browser/service/teaching-captures/drafts.sqlite3'
path.parent.mkdir(parents=True); db=sqlite3.connect(path)
db.execute('CREATE TABLE teaching_jobs(draft TEXT PRIMARY KEY,status TEXT,guide TEXT)')
for i,g in enumerate(json.load(sys.stdin)):
    draft=str(uuid.uuid4());g.update(guideId='taught-'+draft,revision=1)
    if i==1:
        prior={**g,'steps':[{'action':'Open retired archive','expectedResult':'Archived report'}]}
        db.execute("INSERT INTO teaching_jobs VALUES (?,'ready',?)",(draft,json.dumps(prior)))
        g['revision']=2;draft=str(uuid.uuid4())
    db.execute("INSERT INTO teaching_jobs VALUES (?,'ready',?)",(draft,json.dumps(g)))
db.commit()
`,root],{input:JSON.stringify(procedures)});
  mcp = spawn(resolve(binary),['mcp','serve'],{env:{PATH:process.env.PATH,HOME:root,AGENT_BROWSER_HOME:join(root,'.agent-browser')},stdio:['pipe','pipe','inherit']});
  stopped = once(mcp,'exit');
  lines = createInterface({input:mcp.stdout});
  const reader=lines[Symbol.asyncIterator]();
  let id=0;
  async function rpc(method,params){
    const key=++id;
    mcp.stdin.write(JSON.stringify({jsonrpc:'2.0',id:key,method,params})+'\n');
    const deadline=setTimeout(()=>mcp.kill(),20000);
    try {
      for (;;) {
        const {done,value}=await reader.next();
        assert(!done,'The candidate MCP closed before answering '+method);
        const reply=JSON.parse(value);
        if(reply.id===key){assert(!reply.error,JSON.stringify(reply.error));return reply.result;}
      }
    } finally {clearTimeout(deadline);}
  }
  await rpc('initialize',{protocolVersion:'2024-11-05',capabilities:{},clientInfo:{name:'fresh-siteguide-agent',version:'1'}});
  mcp.stdin.write(JSON.stringify({jsonrpc:'2.0',method:'notifications/initialized'})+'\n');
  chrome=await chromium.launch({executablePath:process.env.AGENT_BROWSER_EXECUTABLE_PATH || '/opt/google/chrome/chrome',headless:true});
  const page=await chrome.newPage();await page.goto(origin);
  let download;
  page.on('download',item=>{download=item;});
  const messages=[{role:'system',content:'You operate a browser through tools. Return one JSON object each turn. Use find_procedures first with {tool:"find_procedures",site,task}. Then select the matching guide with {tool:"use_procedure",name} and complete the task by pressing visible controls with {tool:"click",label}. Use exactly the observed label. A new tool observation follows each call.'},{role:'user',content:JSON.stringify({site:origin,task})}];
  let found=[],selected=false;
  for(let turn=0;turn<8&&!download;turn++){
    const response=await fetch('http://127.0.0.1:11434/api/chat',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({model,messages,stream:false,format:'json',think:false,options:{temperature:0,num_ctx:4096}}),signal:AbortSignal.timeout(120000)});
    assert(response.ok,'Ollama status '+response.status);
    const {message}=await response.json();const call=JSON.parse(message.content);messages.push({role:'assistant',content:message.content});
    let observation;
    if(call.tool==='find_procedures'){
      assert.equal(call.site,origin);
      const result=await rpc('tools/call',{name:'browser_discover',arguments:{category:'playbooks',site:call.site,task:call.task}});
      const body=JSON.parse(result.content[0].text);assert(body.success,JSON.stringify(body));found=body.data.guides;assert.equal(found.length,2);
      observation=found.map(({name,goal,steps})=>({name,goal,steps}));
    }else if(call.tool==='use_procedure'){
      assert.equal(call.name,'Collections ledger');assert.equal(found.find(g=>g.name===call.name).revision,2);selected=true;
      observation={buttons:await page.getByRole('button').allTextContents()};
    }else{
      assert.equal(call.tool,'click');assert(selected,'A guide must be selected');
      await page.getByRole('button',{name:call.label,exact:true}).click({timeout:5000});
      observation={buttons:await page.getByRole('button').allTextContents(),status:await page.getByRole('status').innerText()};
    }
    console.log('Agent',call.tool,call.label || call.name || '');
    messages.push({role:'user',content:JSON.stringify({observation})});
  }
  assert(download,'An export was not downloaded');
  assert.equal(await readFile(await download.path(),'utf8'),'Collections,'+source+'\n');
  console.log('Verified downloaded CSV for the assigned report and the source drawer from the selected guide.');
}finally{
  lines?.close();mcp?.stdin.end();mcp?.kill();await stopped;await chrome?.close();
  await new Promise(resolve=>site.close(resolve));await rm(root,{recursive:true,force:true});
}
