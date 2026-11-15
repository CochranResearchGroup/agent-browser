import assert from 'node:assert/strict';
import {mkdtemp,mkdir as mkdirOwned,writeFile as writeFileOwned,access,rm,chmod} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {connectHostedAuthHelper} from '../packages/client/src/hosted-auth-helper.js';

// Provider-free installation boundary. The opt-in standalone bootstrap and owner
// compositions separately qualify actual Auth SDK/broker/authority source.
// Fixture privacy is explicit, independent of the service or shell umask.
const mkdir=(path,options={})=>mkdirOwned(path,{...options,mode:0o700});
const writeFile=(path,data,options={})=>writeFileOwned(path,data,{...options,mode:0o600});
const root=await mkdtemp(join(tmpdir(),'auth-client-installation-'));
const previous=process.env.CODEX_THREAD_ID;process.env.CODEX_THREAD_ID='synthetic-caller';
try{
 for(const scenario of ['verified','wrong-producer','unsafe','unsafe-verifier','missing-export']){
  const candidate=join(root,scenario),marker=join(candidate,'imported');
  await mkdir(join(candidate,'scripts'),{recursive:true});await mkdir(join(candidate,'src'));
  const metadata={product:scenario==='wrong-producer'?'codex-bots':'auth-receipts',contractVersion:1,identity:'synthetic-identity',sourceRevision:'synthetic-source'};
  await writeFile(join(candidate,'scripts/verify-installation-candidate.mjs'),scenario==='unsafe'?`export async function verifyCandidate(){throw Object.assign(Error('invalid'),{code:'auth_sdk_invalid'});}`:`export async function verifyCandidate(){return ${JSON.stringify(metadata)};}`);
  await writeFile(join(candidate,'src/auth-client.mjs'),`import {writeFile} from 'node:fs/promises';await writeFile(${JSON.stringify(marker)},'imported');${scenario==='missing-export'?'':`export function createHostedAuthClient({threadId}){return {async call(operation,args){if(operation==='stop_authentication_journey'){if(args.journeyId==='unavailable')throw Object.assign(Error('down'),{code:'auth_unavailable'});return {...args,state:'stopped',control:{epoch:args.expectedEpoch+1}};}if(operation==='denied')throw Object.assign(Error('denied'),{code:'auth_not_authorized'});return {operation,caller:threadId(),args};}};}`}`);
  if(scenario==='unsafe-verifier')await chmod(join(candidate,'scripts/verify-installation-candidate.mjs'),0o666);
  if(scenario==='verified'){
   const client=await connectHostedAuthHelper({installationRoot:candidate});assert.equal(client.installation.product,'auth-receipts');
   assert.deepEqual(await client.helper('inspect',{}),{operation:'inspect',caller:'synthetic-caller',args:{}});
   await assert.rejects(client.helper('denied',{}),{code:'auth_not_authorized'});
   const intent={idempotencyKey:'one',delegationId:'existing',websiteOrigin:'https://example.test',account:'personal',targetId:'target',purpose:'Sign in',requestedAt:100};
   assert.deepEqual((await client.beginJourney(intent)).args,intent);
   assert.deepEqual((await client.inspectJourney({journeyId:'original'})).args,{journeyId:'original'});
   assert.equal((await client.resumeJourney({journeyId:'original',expectedEpoch:2})).operation,'resume_authentication_journey');
   const browserCalls=[];
   const browser={async callTool(name,args){browserCalls.push({name,args});return {content:[{type:'text',text:JSON.stringify({success:true,data:{taskId:'task',browserId:'browser',control:{owner:'human',epoch:8,pendingOutcomeCount:1,pendingOutcomes:[{requestId:'original-input',state:'uncertain_in_flight'}]}}})}]};}};
   const intervention=await client.interveneJourney({journeyId:'original',expectedEpoch:2,taskId:'task',browserId:'browser',expectedBrowserEpoch:7,reason:'Correct helper',browser});
   assert.equal(intervention.state,'browser_held');
   assert.equal(intervention.journey.state,'stopped');
   assert.deepEqual(intervention.control.pendingOutcomes,[{requestId:'original-input',state:'uncertain_in_flight'}]);
   assert.deepEqual(browserCalls.map(x=>x.args.operation),['takeover']);
   const unavailable=await client.interveneJourney({journeyId:'unavailable',expectedEpoch:2,taskId:'task',browserId:'browser',expectedBrowserEpoch:7,reason:'Correct helper',browser});
   assert.equal(unavailable.state,'browser_held');assert.equal(unavailable.helperStop,'unconfirmed');
   assert.equal(unavailable.heldFor,'auth_unavailable');
   assert.deepEqual(browserCalls.map(x=>x.args.operation),['takeover','takeover'],'No return, override, input or effect replay');
   await assert.rejects(client.beginJourney({...intent,password:'forbidden'}),{code:'auth_invalid_request'});
   await assert.rejects(client.interveneJourney({journeyId:'original',expectedEpoch:2,taskId:'task',browserId:'different',expectedBrowserEpoch:7,reason:'Correct helper',browser}),{code:'browser_control_takeover_unconfirmed'});
   const refused={async callTool(){return {isError:true,content:[{type:'text',text:JSON.stringify({success:false,error:'browser_control_epoch_changed'})}]};}};
   await assert.rejects(client.interveneJourney({journeyId:'original',expectedEpoch:2,taskId:'task',browserId:'browser',expectedBrowserEpoch:7,reason:'Correct helper',browser:refused}),{code:'browser_control_takeover_unconfirmed'});


  }else{
   await assert.rejects(connectHostedAuthHelper({installationRoot:candidate}),{code:['unsafe','unsafe-verifier'].includes(scenario)?'auth_sdk_invalid':'auth_sdk_incompatible'});
   if(scenario!=='missing-export')await assert.rejects(access(marker),{code:'ENOENT'},'Refused producer cannot execute SDK');
  }
 }
 console.log('Standalone SDK loader verifies producer before SDK import and preserves real authorization errors');
}finally{if(previous===undefined)delete process.env.CODEX_THREAD_ID;else process.env.CODEX_THREAD_ID=previous;await rm(root,{recursive:true,force:true});}
