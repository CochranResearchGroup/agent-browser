const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const http = require('node:http');
const {chromium} = require('playwright');
const {buildWorkspaceViewportFixture} = require('./lib/workspace-viewport-browser-fixture.cjs');

const selection = {desktopId:'fixture-display', tabId:'observed-window', site:'https://example.test/secret?token=private', slot:7, generation:4};
const recordingId = '1234567890abcdef'.repeat(2);
const captureWindow = `<!doctype html><body id="viewer" data-slot="7" data-generation="4">
  <button id="record-viewer" aria-label="Record">Record</button><output class="recording-result"></output>
  <select aria-label="Recording mode"><option value="video">Video</option></select>
  <section data-source-kind="client_input"><div class="audio-local-device">
    <select id="device"><option value="">Choose input</option></select><button id="permission">Allow microphone access</button>
  </div><input type="checkbox" id="mic" aria-label="Recording · My microphone"></section>
  <script>
    const model = parent.fixture;
    const record = document.querySelector('#record-viewer'), result = document.querySelector('output');
    const device=document.querySelector("#device"), permission=document.querySelector("#permission");
    function grant() { device.add(new Option('Fixture default','fixture')); permission.hidden=true; }
    if (model.mode==='preapproved') { grant(); device.value='fixture'; }
    if (model.mode==='first-use') {
      const row=document.querySelector('[data-source-kind]');
      const setup=document.createElement('button');setup.textContent='Set up microphone recording';
      row.replaceWith(setup);
      setup.onclick=()=>{ model.setups++;setup.disabled=true;setTimeout(()=>setup.replaceWith(row),25); };
    }
    permission.onclick=()=>{ model.prompts++; permission.disabled=true; setTimeout(()=>{
      if (model.mode!=='denied') grant();
      permission.disabled=false;
    },30); };
    record.onclick=()=>{
      if (record.getAttribute('aria-label')==='Record') {
        model.starts++; model.narrated=mic.checked;
        record.setAttribute('aria-label','Cancel recording startup');
        setTimeout(()=>{result.title=mic.checked?'Recording video, selected audio and your input':'Recording silent video and your input'; record.setAttribute('aria-label','Stop recording');},30);
      } else {
        model.stops++; record.setAttribute('aria-label','Saving recording');
        setTimeout(()=>{result.title='Recording saved';record.setAttribute('aria-label','Record');
          const link=document.createElement('a');link.setAttribute('aria-label','Download recording manifest');link.href='/api/v1/recordings/${recordingId}/manifest.json';result.append(link);},60);
      }
    };
  </script>`;

(async()=>{
  const root=path.resolve(__dirname,'..'), dir=fs.mkdtempSync(path.join(os.tmpdir(),'ab-teach-desktop-'));
  let server, browser;
  try {
    await buildWorkspaceViewportFixture(root,path.join(__dirname,'fixtures/teach-desktop.tsx'),dir);
    server=http.createServer((req,res)=>{
      if(req.url==='/bundle.js') {res.setHeader('Content-Type','text/javascript; charset=utf-8');return res.end(fs.readFileSync(path.join(dir,'bundle.js')));}
      res.setHeader('Content-Type','text/html; charset=utf-8');
      if(req.url==='/viewer') return res.end(captureWindow);
      const mode=new URL(req.url,'http://localhost').searchParams.get('mode');
      return res.end(`<div id="teaching-fixture"></div><iframe data-native-viewer-state="ready" data-desktop-id="fixture-display" src="/viewer"></iframe>
        <script>window.fixture={mode:${JSON.stringify(mode)},starts:0,stops:0,prompts:0,setups:0};window.teachFixture=${JSON.stringify(selection)};</script><script src="/bundle.js"></script>`);
    });
    await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
    browser=await chromium.launch({headless:true});
    for(const mode of ['preapproved','first-use','denied']) {
      const context=await browser.newContext(), page=await context.newPage();
      const seen=[]; let releaseAttach; const attachmentPending=new Promise(resolve=>{releaseAttach=resolve;});
      await page.route('**/api/dashboard/siteguides',async route=>{
        const body=route.request().postDataJSON();seen.push(body);
        if(body.operation==='begin_capture') {
          assert.equal(body.site,'https://example.test');
          assert.equal(body.priorGuideId,mode==='first-use'?'taught-working':undefined);
          return route.fulfill({json:{success:true,data:{...body,taskId:body.draftId}}});
        }
        assert.equal(body.operation,'attach_capture');assert.equal(body.recordingId,recordingId);
        await attachmentPending;
        return route.fulfill({json:{success:true,data:{draftId:body.draftId}}});
      });
      await page.route('**/api/v1/recordings/*/context',r=>{
        const body=r.request().postDataJSON();assert.equal(body.taskId,seen[0].draftId);assert.equal(body.sessionId,seen[0].draftId);
        return r.fulfill({json:{state:'complete'}});
      });
      await page.route('**/api/v1/recordings/*/grant',r=>r.fulfill({json:{accessToken:'synthetic'}}));
      if (mode !== 'denied') await context.addInitScript(({mode})=>sessionStorage.setItem('siteguides.reteach',JSON.stringify({guideId:'taught-working',name:'Sales export',origin:mode==='first-use'?'https://example.test':'https://other.test'})),{mode});
      await page.goto(`http://127.0.0.1:${server.address().port}/?mode=${mode}`);
      await page.getByRole('button',{name:mode==='first-use'?'Reteach Sales export':'Teach this site'}).click();
      if(mode==='denied') {
        await page.getByRole('button',{name:'Retry microphone'}).waitFor();
        assert.equal(await page.evaluate(()=>fixture.starts),0);
        await page.getByRole('button',{name:'Record screen only'}).click();
        assert.equal(seen.filter(r=>r.operation==='begin_capture').length,1);
      }
      await page.getByText('Recording · Desktop 7').waitFor({timeout:8000}).catch(async e=>{console.error(mode,await page.locator('.teach-desktop').innerText(),await page.evaluate(()=>fixture));throw e;});
      assert.equal(await page.evaluate(()=>fixture.narrated),mode!=='denied');
      assert.equal(await page.evaluate(()=>fixture.prompts),mode==='preapproved'?0:1);
      assert.equal(await page.evaluate(()=>fixture.setups),mode==='first-use'?1:0);
      if(mode!=='denied') {
        await page.getByRole('button',{name:'Mute narration'}).click();
        assert.equal(await page.frameLocator('iframe').locator('#mic').isChecked(),false);
        await page.getByRole('button',{name:'Unmute narration'}).click();
        assert.equal(await page.frameLocator('iframe').locator('#mic').isChecked(),true);
      }
      await page.getByRole('button',{name:'Stop teaching recording'}).click();
      await page.getByText('Saving recording…').waitFor();
      await page.waitForRequest(r=>r.url().endsWith('/api/dashboard/siteguides')&&r.postDataJSON().operation==='attach_capture');
      assert.equal(await page.getByText('Recording saved',{exact:true}).count(),0);
      releaseAttach();await page.getByText('Recording saved',{exact:true}).waitFor();
      assert.equal(await page.evaluate(()=>fixture.stops),1);
      if(mode==='denied') assert.equal(await page.evaluate(()=>localStorage.getItem('agent-browser.teach.narration')),'off');
      await context.close();
    }
    console.log('Teach workspace covers approved and first-use narration, denied recovery into the original draft, mute and finalized attachment.');
  } finally {
    await browser?.close(); if(server)await new Promise(resolve=>server.close(resolve));
    fs.rmSync(dir,{recursive:true,force:true});
  }
})().catch(error=>{console.error(error);process.exitCode=1;});
