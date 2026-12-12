const assert=require('node:assert/strict'),fs=require('node:fs'),os=require('node:os'),path=require('node:path'),http=require('node:http');
const {chromium}=require('playwright');const {buildWorkspaceViewportFixture}=require('./lib/workspace-viewport-browser-fixture.cjs');
// Keep discovery gates open until a branded browser is actually selected.
async function exerciseHostBrowser(browser, origin) {
  const page=await browser.newPage();
  const selection={buildId:'custom',expectedSha256:'d'.repeat(64),executablePath:'/opt/vendor/chromium'};
  const requests=[];
  await page.route('**/api/dashboard/browser-launch**',async route=>{
    const req=route.request();
    if(req.method()==='GET')return route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-catalog.v1',builds:[],profiles:[]}}});
    const intent=req.postDataJSON(); requests.push(intent);
    if(intent.action==='browse_build_directory'){
      const entry=intent.path==='/opt'?{name:'vendor',path:'/opt/vendor',directory:true}:{name:'chromium',path:selection.executablePath,directory:false};
      return route.fulfill({json:{success:true,data:{directory:intent.path,parent:'/opt',entries:[entry]}}});
    }
    if(intent.action==='inspect_build_path')return route.fulfill({json:{success:true,data:{build:{id:selection.buildId,name:'chromium',family:'chromium',version:'152.1',available:true,selection}}}});
    return route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-launch.v1',operationId:intent.operationId,state:'ready',taskId:'task',browserId:'browser',tabId:'tab',profileId:'profile',sessionName:'custom-browser'}}});
  });
  try {
    await page.goto(origin);
    await page.getByRole('button',{name:'Open browser',exact:true}).click();
    await page.getByText('Custom browser',{exact:true}).click();
    await page.getByRole('button',{name:'/opt',exact:true}).click();
    await page.getByRole('button',{name:'vendor',exact:true}).click();
    await page.getByRole('button',{name:'chromium',exact:true}).click();
    await page.getByRole('button',{name:'Open: Chromium 152.1',exact:true}).click();
    await page.waitForFunction(()=>!document.querySelector('[role="dialog"]'));
    assert.deepEqual(requests.slice(0,3).map(r=>r.path),['/opt','/opt/vendor',selection.executablePath]);
    assert.equal(requests.length,4);
    assert.deepEqual(requests[3].buildSelection,selection);
    assert.equal(requests[3].profileMode,'disposable');
    assert.equal(requests[3].confirmProfileBuildChange,false);
  } finally {await page.close();}
}
async function exerciseIndependentPicker(browser, origin) {
  const page = await browser.newPage();
  const build = (id, version, sha) => ({
    id, family: 'brave', version, name: 'brave', available: true, nativeBinary: true,
    selection: {buildId: id, expectedSha256: sha.repeat(64)},
  });
  const current = build('brave-stable', '157.1.99.57', 'a');
  const alias = build('brave-alias', current.version, 'a');
  const older = build('brave-older', '156.1.1.1', 'b');
  let known = [current, alias, older];
  const inspected = [];
  let pauseInventory = false, releaseBuilds, releaseProfiles, sent = [];
  let buildWait = new Promise(resolve => { releaseBuilds = resolve; });
  let profileWait = new Promise(resolve => { releaseProfiles = resolve; });
  let signalProfile, profileRequested = new Promise(resolve => { signalProfile = resolve; });
  await page.route('**/api/dashboard/browser-launch**', async route => {
    const req = route.request();
    if (req.method() === 'POST') {
      sent.push(req.postDataJSON());
      known = [older];
      return route.fulfill({status:409,json:{success:false,error:'workspace_launch_refused_no_effect:browser_build_unavailable:refresh discovery',outcome:'refused_no_effect'}});
    }
    const params = new URL(req.url()).searchParams;
    if(params.has('operationId')) {
      inspected.push(params.get('operationId'));
      return route.fulfill({status:409,json:{success:false,error:'workspace_launch_operation_not_recorded',outcome:'unknown'}});
    }
    const part = params.get('part');
    if (part === 'profiles') { signalProfile(); await profileWait; }
    if (part === 'builds' && pauseInventory) await buildWait;
    await route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-catalog.v1',builds:part==='builds'?known:[],profiles:[]}}});
  });
  try {
    await page.goto(origin);
    const open = page.getByRole('button',{name:'Open browser',exact:true});
    await open.click();
    await profileRequested;
    const brave = page.getByRole('button',{name:'Open Brave',exact:true});
    await brave.waitFor();
    assert.equal(await brave.isEnabled(),true);
    await page.getByText('Other Brave builds').click();
    assert.equal(await page.getByRole('button',{name:'Open Brave 156.1.1.1'}).count(),1);
    assert.equal(await page.getByRole('group',{name:'Installed browsers'}).getByRole('button').count(),2,'equivalent launcher collapsed');
    await page.keyboard.press('Escape');
    pauseInventory = true;
    await page.reload();
    await open.click();
    await brave.waitFor({timeout:3000});
    await page.getByLabel('Connection mode').selectOption('cdp');
    await brave.click();
    await page.getByRole('alert').filter({hasText:'Brave 157.1.99.57 is no longer available'}).waitFor();
    assert.equal(sent.length,1);
    assert.equal(sent[0].buildSelection.buildId,current.id);
    assert.equal(sent[0].mode,'cdp');
    assert.equal(sent[0].profileMode,'disposable');
    await page.getByRole('button',{name:'Retry',exact:true}).click();
    await page.getByRole('alert').filter({hasText:'Brave 157.1.99.57 is no longer available'}).waitFor();
    assert.deepEqual(inspected,[sent[0].operationId]);
    assert.equal(sent.length,2);
    assert.deepEqual(sent[1],sent[0],'retry following a proven refusal retains the original immutable launch identity');
    await page.getByRole('button',{name:'Change choices'}).click();
    releaseBuilds();
    await page.waitForFunction(() => document.querySelector('[aria-label="Open Brave"]')?.textContent.includes('156.1.1.1'));
  } finally {
    releaseBuilds(); releaseProfiles(); await page.close();
  }
}
(async()=>{const root=path.resolve(__dirname,'..'),dir=fs.mkdtempSync(path.join(os.tmpdir(),'manual-launch-'));let server,browser;
try{await buildWorkspaceViewportFixture(root,path.join(root,'scripts/fixtures/manual-browser-launch.tsx'),dir);server=http.createServer((req,res)=>{res.setHeader('Content-Type',req.url==='/bundle.js'?'application/javascript':req.url==='/style.css'?'text/css':'text/html');res.end(req.url==='/bundle.js'?fs.readFileSync(path.join(dir,'bundle.js')):req.url==='/style.css'?'body{margin:0;font:14px sans-serif;background:#102025;color:#ddd}button,input,select{font:inherit}'+fs.readFileSync(path.join(root,'packages/dashboard/src/app/globals.css'),'utf8').split('/* Native workspace keeps navigation compact and the desktop unobstructed. */')[1]:'<link rel="stylesheet" href="/style.css"><div id="root"></div><script src="/bundle.js"></script>')});await new Promise(r=>server.listen(0,'127.0.0.1',r));browser=await chromium.launch({headless:true});const page=await browser.newPage();const requests=[],errors=[];page.on('pageerror',e=>errors.push(e.message));let lost=false,allowReadback=false,refused=false,manyProfiles=0;
await page.route('**/api/dashboard/browser-launch**',async route=>{const req=route.request();if(req.method()==='GET'){if(req.url().includes('operationId=')&&lost&&!allowReadback)return route.fulfill({status:409,json:{success:false,outcome:'unknown',error:'Allocation pending'}});if(req.url().includes('operationId='))return route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-launch.v1',operationId:new URL(req.url()).searchParams.get('operationId'),state:'ready',taskId:'task-first',sessionName:'manual-first',profileId:'disposable:first',browserId:'browser-first',tabId:'tab-first'}}});return route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-catalog.v1',builds:[{id:'chrome-build',name:'Chrome',family:'chrome',version:'153',available:true,nativeBinary:true,selection:{buildId:'chrome-build',expectedSha256:'a'.repeat(64)}},{id:'chromium-build',name:'Chromium',family:'chromium',version:'150',available:true,nativeBinary:true,selection:{buildId:'chromium-build',expectedSha256:'b'.repeat(64)}}],profiles:[...Array.from({length:manyProfiles},(_,i)=>({id:'large-'+i,name:'Large profile '+i,mode:'cdp_free',activeTaskCount:0,canShareTabs:false,accountLabels:[]})),{id:'work',name:'Work profile',mode:'cdp',browserId:'browser-work',taskId:'task-work',sessionName:'work',tabId:'tab-work',activeTaskCount:1,accountLabels:['person@example.test'],family:'chrome',version:'153',canShareTabs:true},{id:'manual-work',name:'Manual work',taskId:'manual-task',sessionName:'manual-session',browserId:'manual-browser',tabId:'manual-tab',mode:'cdp_free',activeTaskCount:1,canShareTabs:false,accountLabels:['manual@example.test']}]}}})}const body=req.postDataJSON();requests.push(body);if(refused)return route.fulfill({status:409,json:{success:false,error:"workspace_launch_refused_no_effect: profile is busy",outcome:"refused_no_effect"}});if(lost)return route.abort();return route.fulfill({json:{success:true,data:{schemaVersion:'agent-browser.workspace-browser-launch.v1',operationId:body.operationId,state:'ready',taskId:'task-first',sessionName:'manual-first',profileId:body.profileId||'disposable:first',browserId:'browser-first',tabId:'tab-first'}}})});
await page.goto('http://127.0.0.1:'+server.address().port);await page.getByRole('button',{name:'Open browser',exact:true}).click();const dialog=page.getByRole('dialog');await dialog.waitFor();await page.getByLabel('Profile kind').selectOption('disposable');assert.equal(await page.getByLabel('Connection mode').inputValue(),'cdp_free');await dialog.getByRole('button',{name:'Open Google Chrome',exact:true}).click();await dialog.waitFor({state:'hidden'});assert.equal(requests[0].profileMode,'disposable');assert.equal(requests[0].mode,'cdp_free');assert.equal(requests[0].url,'about:blank');assert.equal(requests[0].leaveOpen,false);assert.equal(requests[0].profileId,undefined);await page.waitForFunction(()=>document.querySelector('#opened').textContent.includes('task-first'));
await page.getByRole('button',{name:'Open browser',exact:true}).click();await page.getByLabel('Profile kind').selectOption('existing');await page.getByLabel('Search profiles').fill('person@example');await page.getByRole('button',{name:'Select Work profile',exact:true}).click();assert.equal(await dialog.getByRole('button',{name:'Open Google Chrome',exact:true}).isDisabled(),true);await page.getByRole('button',{name:'Use current browser mode',exact:true}).click();assert.equal(await page.getByLabel('Connection mode').inputValue(),'cdp');await dialog.getByRole('button',{name:'Open Google Chrome',exact:true}).click();await dialog.waitFor({state:'hidden'});assert.equal(requests[1].profileId,'work');assert.equal(requests[1].profileMode,'existing');assert.equal(requests[1].mode,'cdp');assert.equal(requests[1].leaveOpen,false);
await page.getByRole('button',{name:'Open browser',exact:true}).click();await page.getByLabel('Keep open after inactivity').check();lost=true;await dialog.getByRole('button',{name:'Open Google Chrome',exact:true}).click();await page.getByRole('alert').filter({hasText:'Retry checks the original launch.'}).waitFor();assert.equal(requests.at(-1).leaveOpen,true);const sent=requests.length;allowReadback=true;await page.getByRole('button',{name:'Retry',exact:true}).click();await page.getByRole('button',{name:'Google Chrome manual-first'}).waitFor();assert.equal(requests.length,sent,'readback cannot replay creation');lost=false;refused=true;await page.getByRole('button',{name:'Open browser',exact:true}).click();await dialog.getByRole('button',{name:'Open Google Chrome',exact:true}).click();await page.getByRole('alert').filter({hasText:'profile is busy'}).waitFor();assert.equal(await page.getByRole('button',{name:'Retry',exact:true}).isEnabled(),true);await page.getByRole('button',{name:'Open browser',exact:true}).click();await page.getByLabel('Profile kind').selectOption('existing');await page.getByRole('button',{name:'Select Manual work',exact:true}).click();assert.equal(await page.getByRole('button',{name:'Return to current task',exact:true}).isVisible(),true);const beforeReturn=requests.length;await page.getByRole('button',{name:'Return to current task',exact:true}).click();await dialog.waitFor({state:'hidden'});assert.equal(requests.length,beforeReturn);assert.match(await page.locator('#opened').innerText(),/manual-task/);manyProfiles=120;await page.setViewportSize({width:390,height:844});await page.getByRole('button',{name:'Open browser',exact:true}).click();await page.getByLabel('Profile kind').selectOption('existing');await page.getByRole('button',{name:'Select Large profile 119',exact:true}).waitFor({state:'attached'});const bounds=await dialog.boundingBox();assert.ok(bounds.y>=0&&bounds.y+bounds.height<=844,'large profile chooser remains bounded on mobile');await page.getByRole('button',{name:'Select Large profile 119',exact:true}).scrollIntoViewIfNeeded();if(process.env.P300_SCREENSHOT_DIR){fs.mkdirSync(process.env.P300_SCREENSHOT_DIR,{recursive:true,mode:0o700});await page.screenshot({path:path.join(process.env.P300_SCREENSHOT_DIR,'manual-large-profiles-mobile.png')});}assert.deepEqual(errors,[]);await exerciseIndependentPicker(browser,'http://127.0.0.1:'+server.address().port);await exerciseHostBrowser(browser,'http://127.0.0.1:'+server.address().port);console.log('Manual launch mounted public API checks passed: defaults, identity search, explicit conflict, exact result, unknown/no replay and readback.');
}finally{await browser?.close();if(server)await new Promise(r=>server.close(r));fs.rmSync(dir,{recursive:true,force:true})}})().catch(e=>{console.error(e);process.exitCode=1});
