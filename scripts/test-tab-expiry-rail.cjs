const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const os=require('node:os');
const http=require('node:http');
const {chromium}=require('playwright');
const {buildWorkspaceViewportFixture}=require('./lib/workspace-viewport-browser-fixture.cjs');

(async()=>{
  const root=path.resolve(__dirname,'..');
  const dir=fs.mkdtempSync(path.join(os.tmpdir(),'tab-expiry-rail-'));
  await buildWorkspaceViewportFixture(root,path.join(root,'scripts/fixtures/tab-expiry-rail.tsx'),dir);
  const server=http.createServer((req,res)=>{
    const files={'/bundle.js':[path.join(dir,'bundle.js'),'application/javascript'],'/styles.css':[path.join(root,'packages/dashboard/src/app/globals.css'),'text/css']};
    const file=files[req.url];
    res.setHeader('Content-Type',file?file[1]:'text/html');
    res.end(file?fs.readFileSync(file[0]):'<link rel="stylesheet" href="/styles.css"><div id="root"></div><script src="/bundle.js"></script>');
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  const browser=await chromium.launch({headless:true,executablePath:process.env.AGENT_BROWSER_TEST_CHROME||'/usr/bin/google-chrome'});
  try{
    const page=await browser.newPage();
    let eligibilityKnown=true;
    const mutations=[];
    const calls=[];
    page.on('request',req=>{if(req.url().includes('/api/'))calls.push(req.url());});
    await page.route('**/api/dashboard/browser-launch',async route=>{
      const cmd=route.request().postDataJSON();mutations.push(cmd);
      const rows=cmd.tabIds.map(id=>({tabId:id,browserId:'fixture',sessionId:'session',deadlineAtMs:100,overdue:eligibilityKnown?id==='tab-1':null}));
      await route.fulfill({json:{success:true,data:{state:cmd.operation==='apply'?'applied':'preview',tabs:rows}}});
    });
    await page.goto('http://127.0.0.1:'+server.address().port);
    const timed=page.getByRole('button',{name:'Timed',exact:true});
    await timed.waitFor();
    assert.equal(await page.locator('.tab-expiry-line').count(),1);
    assert.equal(await page.locator('svg[aria-label="Open tab"]').count(),3);
    await timed.focus();
    const tooltip=page.getByRole('tooltip',{name:/This tab expires in/});
    await tooltip.waitFor();
    await page.getByRole('button',{name:'Held one',exact:true}).hover();
    await page.getByText('Keep open is enabled for this tab.').first().waitFor();
    const before=calls.length;
    await timed.click();
    await page.waitForFunction(()=>location.search.includes('tab-0'));
    assert.equal(calls.length,before,'selecting/inspecting a tab performs no retention requests');
    for(const [button,expected] of [['Use normal expiry for Held one',['tab-1']],['Use normal expiry for selected tabs',['tab-1','tab-2']]]){
      await page.getByRole('button',{name:button,exact:true}).click();
      const dialog=page.getByRole('dialog',{name:'Use normal expiry'});
      if(expected.length>1){await dialog.getByLabel('Held one').check();await dialog.getByLabel('Held two').check();}
      await dialog.getByRole('button',{name:'Preview selected tabs'}).click();
      await dialog.getByText(/Already overdue/).waitFor();
      if(expected.length>1)await dialog.getByText(/Within the inactivity window/).waitFor();
      assert.deepEqual(mutations.at(-1).tabIds,expected);
      await dialog.getByRole('button',{name:'Apply to selected tabs'}).click();
      await dialog.waitFor({state:'hidden'});
      assert.deepEqual(mutations.at(-1).tabIds,expected);
      assert.deepEqual(mutations.at(-1).preview.map(r=>r.tabId),expected);
    }
    assert.deepEqual(mutations.map(m=>m.operation),['preview','apply','preview','apply']);
    eligibilityKnown=false;
    await page.getByRole('button',{name:'Use normal expiry for Held one',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Use normal expiry'});
    await dialog.getByRole('button',{name:'Preview selected tabs'}).click();
    await dialog.getByText(/Eligibility not yet known/).waitFor();
    assert.equal(await dialog.getByRole('button',{name:'Apply to selected tabs'}).isEnabled(),false);
    eligibilityKnown=true;
    await dialog.getByRole('button',{name:'Refresh preview'}).click();
    await dialog.getByText(/Already overdue/).waitFor();
    assert.equal(await dialog.getByRole('button',{name:'Apply to selected tabs'}).isEnabled(),true);
    console.log('Mounted expiry countdown, keyboard and hover details, immediate selection, selected single/bulk preview and apply passed.');
  }finally{await browser.close();await new Promise(resolve=>server.close(resolve));fs.rmSync(dir,{recursive:true,force:true});}
})().catch(e=>{console.error(e);process.exitCode=1;});
