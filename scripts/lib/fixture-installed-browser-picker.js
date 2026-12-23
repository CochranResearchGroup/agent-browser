import assert from 'node:assert/strict';
import {readFileSync, realpathSync} from 'node:fs';
import {basename} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {chromium} from 'playwright';
import {stableObservation,stableUpperMs} from '../smoke-bound-viewer-outage.js';

/** Use the real picker, owner, Brave process, Remote View canvas and receiver. */
export async function exerciseInstalledBrowserPicker({chrome, env, cookie, dashboardCookie, probe, processes, onAllocated}) {
  const browser = await chromium.launch({
    executablePath: chrome, headless: true, env,
    args: ['--no-sandbox', '--no-proxy-server', '--host-resolver-rules=MAP browser.p238.test 127.0.0.1, MAP native.p238.test 127.0.0.1'],
  });
  const context = await browser.newContext({ignoreHTTPSErrors: true, viewport:{width:1400,height:1000}});
  const stamp = () => process.hrtime.bigint();
  const ms = (start,end=stamp()) => Math.round(Number(end-start)/1e6);
  let releaseProfiles, releaseBuilds;
  const holdBuilds = new Promise(resolve => {releaseBuilds=resolve;});
  const holdProfiles = new Promise(resolve => {releaseProfiles=resolve;});
  const page = await context.newPage();
  const failures = [];
  page.on('response', async response => {
    if(!response.url().includes('/api/')) return;
    try {
      const body=await response.json();
      if(response.status()>=400 || body.success===false || body.data?.status==='failed')
        failures.push({path:new URL(response.url()).pathname,status:response.status(),message:body.error?.message ?? body.error ?? body.data?.error ?? body.code});
    } catch {}
  });
  try {
    await context.addCookies([[cookie,'native.p238.test'],[dashboardCookie,'browser.p238.test']].map(([value,domain])=>({
      name:value.split('=')[0],value:value.split('=')[1],domain,path:'/',httpOnly:true,secure:true,
    })));
    page.setDefaultTimeout(30000);
    let delayedRequests=0;
    let delayedBuildRequests=0;
    let delayBuilds=false;
    await page.route('**/api/dashboard/browser-launch?part=builds', async route=>{
      if(delayBuilds) {
        delayedBuildRequests++;
        await holdBuilds;
      }
      await route.continue().catch(()=>{});
    });
    await page.route('**/api/dashboard/browser-launch?part=profiles', async route=>{
      delayedRequests++;
      await holdProfiles;
      await route.continue().catch(()=>{});
    });
    await page.goto('https://browser.p238.test:55440/browsers');
    const open = page.getByRole('button',{name:'Open browser',exact:true});
    const brave = page.getByRole('button',{name:'Open Brave',exact:true});
    await open.waitFor();
    // Measure from the actual button event to the first painted, enabled Brave
    // control independently of Playwright click actionability and IPC.
    await page.evaluate(()=>{
      window.pickerPaints=[];
      document.addEventListener('click',event=>{
        if(!event.target.closest('button[aria-label="Open browser"]'))return;
        const started=performance.now();
        function observe() {
          const button=document.querySelector('button[aria-label="Open Brave"]');
          if(!button || button.disabled || !button.getClientRects().length) return requestAnimationFrame(observe);
          requestAnimationFrame(()=>window.pickerPaints.push(Math.round(performance.now()-started)));
        }
        requestAnimationFrame(observe);
      },true);
    });
    const beforeCold=await stableObservation();
    const cold=stamp();
    await open.click(); await brave.waitFor();
    assert(await brave.isEnabled());
    const firstSelectionMs=ms(cold);
    const firstSelectionUpperMs=stableUpperMs(beforeCold,await stableObservation());
    await page.waitForFunction(()=>window.pickerPaints.length===1);
    await page.keyboard.press('Escape');
    delayBuilds=true;
    const beforeWarm=await stableObservation();
    const warm=stamp();
    await open.click(); await brave.waitFor();
    assert(await brave.isEnabled());
    const cachedSelectionMs=ms(warm);
    const cachedSelectionUpperMs=stableUpperMs(beforeWarm,await stableObservation());
    await page.waitForFunction(()=>window.pickerPaints.length===2);
    const [coldClickToPaintMs,cachedClickToPaintMs]=await page.evaluate(()=>window.pickerPaints);
    assert(delayedBuildRequests>0 && delayedRequests>0,'cached Brave must be usable while both reads remain held');
    await page.getByLabel('Starting URL').fill('http://127.0.0.1:55448/');
    assert.equal(await page.getByLabel('Connection mode').inputValue(),'cdp_free');
    const loseResponse=process.env.AGENT_BROWSER_SMOKE_LOST_LAUNCH_RESPONSE==='1';
    let submitted=0, original;
    if(loseResponse) {
      await page.exposeFunction('reportAllocatedLaunch',reply=>{
        submitted++;
        original=reply;
        if(reply.success) onAllocated(reply.data);
      });
      await page.evaluate(()=>{
        const fetch=window.fetch;
        window.fetch=async function(input,init) {
          const reply=await fetch.call(this,input,init);
          if(init?.method==='POST' && new URL(reply.url).pathname==='/api/dashboard/browser-launch') {
            await window.reportAllocatedLaunch(await reply.clone().json());
            throw new TypeError('Fixture dropped the completed launch response');
          }
          return reply;
        };
      });
    }
    const response=page.waitForResponse(r=>{
      const url=new URL(r.url());
      return url.pathname==='/api/dashboard/browser-launch' && (loseResponse
        ? r.request().method()==='GET' && url.searchParams.has('operationId')
        : r.request().method()==='POST');
    },{timeout:65000});
    const beforeLaunch=await stableObservation();
    const selection=stamp();
    await brave.click();
    const reply=await (await response).json();
    assert(reply.success,JSON.stringify(reply));
    const launchResponseMs=ms(selection);
    if(loseResponse) {
      assert.equal(submitted,1);
      assert(original?.success,'real owner must allocate before losing the response');
      for(const key of ['operationId','browserId','taskId','tabId'])assert.equal(reply.data[key],original.data[key],key);
    } else onAllocated(reply.data);
    assert(delayedRequests>0);
    const ownedBrave=processes().filter(pid=>{
      try {
        const argv=readFileSync('/proc/'+pid+'/cmdline','utf8').trim().split(/[\0\s]+/);
        let image;
        try {image=realpathSync('/proc/'+pid+'/exe');} catch {image=argv[0];}
        return basename(image)==='brave' && argv.some(arg=>arg.startsWith('--user-data-dir=')) && !argv.some(arg=>arg.startsWith('--type=') || arg.startsWith('--remote-debugging'));
      } catch {return false;}
    });
    assert.equal(ownedBrave.length,1,'exactly one actual Brave browser should have been launched');
    const native = page.frameLocator('iframe[title="Native Remote View desktop"]').locator('#desktop-surface');
    await native.waitFor({timeout:45000});
    // Wait for the selected Brave receiver to paint before sending one gesture.
    const frame=await native.elementHandle().then(el=>el.ownerFrame());
    await frame.waitForFunction(()=>[...document.querySelectorAll('#desktop-surface canvas')].some(canvas=>{
      if(canvas.width<2||canvas.height<2)return false;
      const pixels=canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
      let matches=0;
      for(let i=0;i<pixels.length;i+=32)if(Math.abs(pixels[i]-44)<8 && Math.abs(pixels[i+1]-97)<8 && Math.abs(pixels[i+2]-76)<8 && ++matches>=100)return true;
      return false;
    }),{},{timeout:30000});
    const launchToViewerPaintMs=ms(selection);
    const eye=frame.locator('#view-only');
    if(await eye.getAttribute('aria-pressed')==='true') {
      page.once('dialog', async dialog => {
        if(dialog.type()==='confirm' && dialog.message().startsWith('Control discouraged')) await dialog.accept();
        else await dialog.dismiss();
      });
      await eye.click();
      await frame.waitForFunction(()=>document.querySelector('#view-only')?.getAttribute('aria-pressed')==='false');
    }
    const canvas=await native.locator('canvas').first().boundingBox();
    assert(canvas?.width>0 && canvas.height>0);
    await page.mouse.click(canvas.x+canvas.width/2,canvas.y+canvas.height/2);
    for(let i=0;i<100&&!probe.events.length;i++)await wait(50);
    assert.deepEqual(probe.events.map(event=>[event.type,event.brave]),[['click',true]]);
    return {firstSelectionMs,firstSelectionUpperMs,cachedSelectionMs,cachedSelectionUpperMs,
      selectionToInputMs:ms(selection,probe.events[0].received),selectionToInputUpperMs:stableUpperMs(beforeLaunch,await stableObservation()),
      coldClickToPaintMs,cachedClickToPaintMs,launchResponseMs,launchToViewerPaintMs,delayedBuildRequests,
      delayedProfileRequests:delayedRequests,braveBrowserCount:ownedBrave.length,trustedNativeClick:true,recoveredLostResponse:loseResponse};
  } catch (error) {
    console.error('Picker fixture state', JSON.stringify({
      receiverPageLoads:probe.pageLoads.length, failures:failures.slice(-15),
      frames:page.frames().map(frame=>new URL(frame.url()).pathname),
      page:(await page.locator('body').innerText().catch(()=>'' )).slice(0,900),
    }));
    throw error;
  } finally {
    releaseBuilds(); releaseProfiles(); await browser.close();
  }
}
