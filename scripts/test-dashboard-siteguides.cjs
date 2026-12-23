const assert=require('node:assert/strict'),fs=require('node:fs'),os=require('node:os'),path=require('node:path'),http=require('node:http');
const {chromium}=require('playwright');const {buildWorkspaceViewportFixture}=require('./lib/workspace-viewport-browser-fixture.cjs');
(async()=>{
 const root=path.resolve(__dirname,'..'),artifacts=fs.mkdtempSync(path.join(os.tmpdir(),'siteguides-mounted-'));let browser,server;
 try{
  await buildWorkspaceViewportFixture(root,path.join(root,'scripts/fixtures/siteguides-library.tsx'),artifacts);
  server=http.createServer((req,res)=>{res.setHeader('Content-Type',req.url==='/bundle.js'?'application/javascript':'text/html');res.end(req.url==='/bundle.js'?fs.readFileSync(path.join(artifacts,'bundle.js')):'<div id="root"></div><div id="native-result"></div><div id="agent-result"></div><script src="/bundle.js"></script>');});await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  browser=await chromium.launch({executablePath:'/opt/google/chrome/chrome',headless:true});const page=await browser.newPage();let agentCalls=0, legacyLists=0, teachingStatus="processing";
  let working={guideId:'taught-sample',name:'Sales',goal:'Export sales',revision:1,allowedOrigins:['https://sales.test'],steps:[{action:'Open reports',expectedResult:'Reports appear'}]};
  const revisions=[structuredClone(working)];let materialConflict=false;
  const routeHandler=async route=>{const request=route.request().postDataJSON();
   let data;
   if (request.operation === 'list_capture_jobs') {
     if (route.request().headers().referer?.includes('replacement')) {
       const jobs = request.draftIds
         ? [{draftId:'newer',name:'Revised export',status:'ready',guideId:'shared'}]
         : [{draftId:'newer',name:'Recording',status:'processing'},{draftId:'older',name:'Original export',status:'ready',guideId:'shared'}];
       return route.fulfill({json:{success:true,data:{jobs}}});
     }
     if (request.before === 42) return route.fulfill({json:{success:true,data:{jobs:[{draftId:'old',name:'Earlier demonstration',status:'failed'}]}}});
     data = {nextCursor:42,jobs:[{draftId:'demo',name:'Recorded task',status:teachingStatus,
       conflict:materialConflict,question:materialConflict?'Keep Posted or use Regional sales?':teachingStatus==='needs_answer'?'Use the newest unpaid invoice?':null,
       failure:teachingStatus==='failed'?'Gateway unavailable':null}]};
   } else if(request.operation === 'retry_capture') {
     assert.equal(request.draftId,'demo');teachingStatus='needs_answer';data={status:'processing'};
   } else if(request.operation === 'answer_capture') {
     assert.equal(request.draftId,'demo');assert.equal(request.answer,'Use the newest unpaid invoice.');
     assert.equal(request.question,'Use the newest unpaid invoice?');teachingStatus='ready';data={status:'processing'};
   } else if(request.operation==='resolve_taught') {
     assert.equal(request.choice,'recorded');assert.equal(request.question,'Keep Posted or use Regional sales?');assert.equal(request.expectedRevision,working.revision);materialConflict=false;teachingStatus='ready';data={guide:working};
   } else if(request.operation==='inspect_taught') {
     data={guide:working,history:revisions.map(r=>r.revision).reverse()};
   } else if(request.operation==='correct_taught'||request.operation==='recover_taught') {
     assert.equal(request.expectedRevision,working.revision);
     const selected=request.operation==='correct_taught'?request.guide:revisions.find(r=>r.revision===request.revision);
     working={...selected,revision:working.revision+1};revisions.push(structuredClone(working));data={guide:working};
   } else if(request.operation==='list'){legacyLists++;data={guides:[{guideId:'sales',rootGuideId:'sales',name:'Daily sales',purpose:'Verify requested dates and CSV content',allowedOrigins:['https://synthetic.invalid'],sourceTaskId:'task',review:'not_reviewed',repeat:'not_validated',source:{state:'unavailable',replayable:false},ordinaryReuseAllowed:false,history:[]}]};}
   else if(request.operation==='inspect_source'){assert.equal(request.taskId,'task');data={recordingId:'a'.repeat(32),video:{sha256:'b'.repeat(64)},narration:{sha256:'c'.repeat(64)},gaps:[{reason:'operator_pause'}]};}
   else if(request.operation==='import_narration')data={taskId:'task',recordingId:'a'.repeat(32),video:{sha256:'b'.repeat(64)},narration:{sha256:'c'.repeat(64)},speechSource:{artifactId:'saved-original',revision:'d'.repeat(64),durationMs:1000}};
   else if(request.operation==='transcribe')data={operationId:'speech-original',request:{...request.range,artifactId:'saved-original',revision:'d'.repeat(64)}};
   else if(request.operation==='read_transcript')data={status:'available',operationId:'speech-original',transcript:{text:'Open Reports and verify requested dates.'}};
   else if(request.operation==='agent_packet'){agentCalls++;assert.equal(request.rootGuideId,request.operationId);data={...request,state:'awaiting_agent',source:{recordingId:'a'.repeat(32)}};}
   else if(request.operation==='lookup_operation'||request.operation==='resume_agent')data={status:'not_observed',retryAuthority:'not_inferred'};
   else throw Error('Unexpected mutation '+request.operation);
   await route.fulfill({json:{success:true,data}});
  };
  await page.route('**/api/dashboard/siteguides',routeHandler);
  const url=`http://127.0.0.1:${server.address().port}`;await page.goto(url);
  await page.getByRole('status').filter({hasText:'Processing'}).first().waitFor();assert.equal(legacyLists,0);
  const progressRequest = await page.waitForRequest(r => r.url().endsWith('/api/dashboard/siteguides') && r.method()==='POST');
  assert.deepEqual(progressRequest.postDataJSON().draftIds,['demo'],'progress refresh requests only visible unfinished drafts');
  const older = page.getByRole('button',{name:'Older teaching jobs'});
  assert.equal(await older.count(),1,'older jobs should be reachable');
  await older.click();
  await page.getByText('Earlier demonstration').waitFor();
  await page.getByRole('button',{name:'Newest teaching jobs'}).click();
  await page.getByText('Recorded task').waitFor();
  const replacement = await browser.newPage();
  await replacement.route('**/api/dashboard/siteguides',routeHandler);
  await replacement.goto(url+'?replacement');
  await replacement.getByText('Original export').waitFor();
  await replacement.getByText('Revised export').waitFor();
  assert.equal(await replacement.getByText('Original export').count(),0,'published revision supersedes the working row');
  await replacement.close();
  await page.getByText('Previously staged guides',{exact:true}).click();
  assert(await page.getByRole('button',{name:'Open native Remote View'}).isDisabled());await page.getByText('Select a browser task to teach this site.').waitFor();
  await page.goto(url+'?selected');await page.getByText('Previously staged guides',{exact:true}).click();await page.getByText('Intended identity does not establish authentication freshness.',{exact:false}).waitFor();
  await page.getByRole('button',{name:'Open native Remote View'}).click();assert.equal(await page.locator('#native-result').textContent(),'native-owner');
  await page.getByLabel('Search SiteGuides').fill('CSV');await page.getByRole('button',{name:'Daily sales',exact:true}).waitFor();
  await page.getByLabel('Finalized teaching source reference').fill('source-1');await page.getByRole('button',{name:'Check finalized evidence'}).click();await page.getByText('Gaps: 1.',{exact:false}).waitFor();
  await page.getByRole('button',{name:'Import selected narration into Speech'}).click();
  await page.getByRole('button',{name:'Transcribe narration 0–1000 ms'}).click();
  await page.getByRole('button',{name:'Read original transcript',exact:true}).click();
  await page.getByText('Open Reports and verify requested dates.',{exact:true}).waitFor();
  await page.getByRole('button',{name:'Ask agent to interpret exact evidence'}).click();await page.getByText('Awaiting ordinary agent interpretation.',{exact:false}).waitFor();assert.equal(agentCalls,1);
  const packet=JSON.parse(await page.locator('#agent-result').textContent());assert.equal(packet.context.profileId,'work');assert.equal(packet.source.recordingId,'a'.repeat(32));assert.equal(packet.agentRequest.sourceKey,'source-1');assert.equal(packet.agentRequest.segments[0].operationId,'speech-original');assert.equal('profileId' in packet.agentRequest,false);
  await page.getByRole('button',{name:'Read original agent publication'}).click();await page.getByText('Original agent publication not observed or pending.',{exact:false}).waitFor();assert.equal(agentCalls,1);
  assert.equal(await page.getByRole('button',{name:'Start a distinct new submission',exact:true}).count(),0,'absence/unknown is not retry authority');
  const positive=await browser.newPage();await positive.route('**/api/dashboard/siteguides',routeHandler);await positive.goto(url+'?selected&unavailable');await positive.getByText('Previously staged guides',{exact:true}).click();
  await positive.getByLabel('Finalized teaching source reference').fill('source-1');await positive.getByRole('button',{name:'Check finalized evidence'}).click();
  await positive.getByRole('button',{name:'Import selected narration into Speech'}).click();await positive.getByRole('button',{name:'Transcribe narration 0–1000 ms'}).click();await positive.getByRole('button',{name:'Read original transcript',exact:true}).click();
  await positive.getByRole('button',{name:'Ask agent to interpret exact evidence'}).click();await positive.getByText('Interpretation unavailable:',{exact:false}).waitFor();
  const original=JSON.parse(await positive.locator('#agent-result').textContent()).agentRequest.operationId,count=agentCalls;
  await positive.getByRole('button',{name:'Start a distinct new submission',exact:true}).click();assert.equal(agentCalls,count,'new intent choice performs no automatic submission');
  assert(await positive.evaluate(key=>sessionStorage.getItem(key)!==null,'siteguides-retained-original:'+original));
  await positive.getByRole('button',{name:'Ask agent to interpret exact evidence'}).click();await positive.getByText('Interpretation unavailable:',{exact:false}).waitFor();
  assert.notEqual(JSON.parse(await positive.locator('#agent-result').textContent()).agentRequest.operationId,original);assert.equal(agentCalls,count+1);
  await page.getByRole('status').filter({hasText:'Processing'}).first().waitFor();
  teachingStatus='failed';
  await page.reload();
  const progress=page.getByRole('region',{name:'Teaching progress'});
  await progress.getByText('Failed',{exact:true}).waitFor();
  await progress.getByRole('button',{name:'Retry'}).click();
  await progress.getByText('Needs your answer',{exact:true}).waitFor();
  await progress.getByLabel('Use the newest unpaid invoice?').fill('Use the newest unpaid invoice.');
  await progress.getByRole('button',{name:'Send answer'}).click();
  await progress.getByText('Ready for agents',{exact:true}).waitFor();
  await progress.getByRole('button',{name:'Inspect instructions'}).click();
  await progress.getByText('Working revision 1',{exact:true}).waitFor({timeout:5000}).catch(async e=>{console.error(await progress.innerText());throw e;});
  await progress.getByLabel('Step 1',{exact:true}).fill('Open posted sales');
  await progress.getByRole('button',{name:'Save corrections'}).click();
  await progress.getByText('Working revision 2').waitFor();
  await progress.getByRole('button',{name:'Reteach this procedure'}).click();
  assert.equal(await page.evaluate(()=>JSON.parse(sessionStorage.getItem('siteguides.reteach')).guideId),'taught-sample');
  await progress.getByText('Earlier revisions',{exact:true}).click();
  await progress.getByRole('button',{name:'Restore revision 1'}).click();
  await progress.getByText('Working revision 3').waitFor();
  assert.equal(await progress.getByLabel('Step 1',{exact:true}).inputValue(),'Open reports');
  materialConflict=true;teachingStatus='needs_answer';await page.reload();
  await progress.getByText('Keep Posted or use Regional sales?').waitFor();
  await progress.getByRole('button',{name:'Use recorded instructions'}).click();
  await progress.getByText('Ready for agents',{exact:true}).waitFor();
  console.log('Mounted SiteGuides: task/profile context, native owner callback, purpose search, finalized evidence, original-operation readback, and automatic teaching job status, retry and answer controls.');
 }finally{await browser?.close();if(server)await new Promise(resolve=>server.close(resolve));fs.rmSync(artifacts,{recursive:true,force:true});}
})().catch(error=>{console.error(error);process.exitCode=1;});
