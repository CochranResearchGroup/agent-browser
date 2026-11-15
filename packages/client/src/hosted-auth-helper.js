// @ts-check
import {realpath,lstat} from 'node:fs/promises';
import {homedir} from 'node:os';
import {join,isAbsolute} from 'node:path';
import {pathToFileURL} from 'node:url';

/** Admit producer code within the owner-only installation trust boundary before
 * executing its verifier. Same-user unrestricted processes are not sandboxed.
 * @param {string} path @param {boolean} directory */
async function ownedInstallationArtifact(path,directory){
  const stat=await lstat(path);
  if(stat.uid!==process.getuid()||stat.mode&0o022||(directory?!stat.isDirectory():!stat.isFile()))throw Object.assign(Error('Auth SDK installation is unsafe; rebuild the owner-controlled candidate'),{code:'auth_sdk_invalid'});
}

const defaultInstallationRoot=()=>join(process.env.XDG_DATA_HOME||join(homedir(),'.local/share'),'auth-receipts/client/current');

/** Shared owner-only installation admission; private discovery stays in Auth's SDK.
 * @param {string} installationRoot */
async function installedAuthSdk(installationRoot){
  if(!isAbsolute(installationRoot))throw Error('Absolute installation required');
  const app=await realpath(installationRoot);
  await ownedInstallationArtifact(app,true);
  await ownedInstallationArtifact(join(app,'scripts'),true);
  await ownedInstallationArtifact(join(app,'src'),true);
  await ownedInstallationArtifact(join(app,'scripts/verify-installation-candidate.mjs'),false);
  const {verifyCandidate}=await import(pathToFileURL(join(app,'scripts/verify-installation-candidate.mjs')).href);
  const verified=await verifyCandidate(app);
  if(verified.product!=='auth-receipts'||verified.contractVersion!==1)throw Object.assign(Error('Install a compatible standalone Auth Receipts client SDK'),{code:'auth_sdk_incompatible'});
  const sdk=await import(pathToFileURL(join(app,'src/auth-client.mjs')).href);
  const installation={product:verified.product,contractVersion:verified.contractVersion,identity:verified.identity,sourceRevision:verified.sourceRevision};
  return{sdk,installation};
}
function installationFailure(error,producerErrors=[]){
  if(['auth_sdk_incompatible','auth_sdk_invalid',...producerErrors].includes(error?.code))throw error;
  throw Object.assign(Error('Standalone Auth Receipts client SDK is unavailable; install its verified client/current candidate before retrying'),{code:'auth_unavailable'});
}

/** Connect for the genuine current Codex caller; enrolled consumers use the
 * distinct entry point below. Connection contents never enter this adapter.
 * @param {{installationRoot?:string,discoveryFile?:string}} [options] */
export async function connectHostedAuthHelper({installationRoot=defaultInstallationRoot(),discoveryFile}={}){
  const callerTaskId=process.env.CODEX_THREAD_ID;
  if(!callerTaskId)throw Object.assign(Error('A current Codex caller is required'),{code:'auth_live_task_required'});
  try{
    const {sdk,installation}=await installedAuthSdk(installationRoot);
    if(typeof sdk.createHostedAuthClient!=='function')throw Object.assign(Error('Installed Auth SDK lacks the supported client export'),{code:'auth_sdk_incompatible'});
    const client=sdk.createHostedAuthClient({discoveryFile,threadId:()=>callerTaskId});
    return ownerAuthHelper(client,installation,callerTaskId,sdk.followCredentialLogin,sdk.discoverLoginChannels);
  }catch(error){return installationFailure(error);}
}

/** @typedef {{operationId:string,recoveryId:string,binding:{taskId:string,browserId:string,profileId:string,tabId:string,origin:string,controlGeneration:string}}} AuthOperationContext */
/** Connect an explicitly enrolled unattended consumer through the verified Auth
 * producer factory. Auth owns discovery/identity/context validation and private
 * transport. No CODEX_THREAD_ID lookup or hosted/discovery fallback occurs here.
 * @param {{installationRoot?:string,discoveryFile:string,operationContext:AuthOperationContext}} options */
export async function connectEnrolledAuthHelper(options){
  if(!options||Object.keys(options).some(key=>!['installationRoot','discoveryFile','operationContext'].includes(key))||typeof options.discoveryFile!=='string'||!isAbsolute(options.discoveryFile)||!options.operationContext||typeof options.operationContext!=='object'||Array.isArray(options.operationContext))throw Object.assign(Error('Invalid enrolled Auth helper request'),{code:'auth_invalid_request'});
  const {installationRoot=defaultInstallationRoot(),discoveryFile,operationContext}=options;
  try{
    const {sdk,installation}=await installedAuthSdk(installationRoot);
    if(typeof sdk.createEnrolledAuthClient!=='function')throw Object.assign(Error('Installed Auth SDK lacks enrolled consumer support'),{code:'auth_sdk_incompatible'});
    const client=await sdk.createEnrolledAuthClient({discoveryFile,operationContext});
    if(typeof client?.call!=='function'||typeof client.callerTaskId!=='string'||!client.callerTaskId)throw Object.assign(Error('Installed Auth SDK returned an incompatible enrolled client'),{code:'auth_sdk_incompatible'});
    return ownerAuthHelper(client,installation,client.callerTaskId,sdk.followCredentialLogin,sdk.discoverLoginChannels);
  }catch(error){return installationFailure(error,['auth_invalid_request','auth_unavailable','auth_not_authorized']);}
}

/** Keep private login policy and uncertain-attempt handling identical for both
 * genuine Codex callers and explicitly enrolled service consumers. */
function ownerAuthHelper(client,installation,callerTaskId,followCredentialLogin,discoverLoginChannels){
  const migration=()=>Object.assign(Error('Installed owner-authority login is unavailable'),{code:'auth_authority_migration_required'});
  const requireOwner=async()=>{
    if(typeof followCredentialLogin!=='function')throw migration();
    let capabilities;try{capabilities=await client.call('auth_capabilities',{});}catch(error){if(error.code==='auth_unknown_operation')throw migration();throw error;}
    if(capabilities?.contractVersion!==1||capabilities.credentialOperations!==true||capabilities.sharedOwnerAuthority!==true||capabilities.legacyCredentialEffects!==false)throw migration();
  };
  const invalid=()=>Object.assign(Error('Invalid owner login request'),{code:'auth_invalid_request'});
  const bound=(request,requestId)=>{if(!request||request.requestId!==requestId||request.mode!=='private'||request.operation!=='login')throw invalid();return request;};
  const journeyCall=async(operation,options,allowed)=>{
    if(!options||typeof options!=='object'||Array.isArray(options)||Object.keys(options).some(key=>!allowed.includes(key)))throw invalid();
    return client.call(operation,options);
  };
  return {
    callerTaskId,installation,
    /** Retain Auth's existing journey identity; Auth validates current authority.
     * requestedAt covers caller preparation time, not a new grant deadline. */
    beginJourney:options=>journeyCall('begin_authentication_journey',options,['idempotencyKey','delegationId','websiteOrigin','account','targetId','purpose','expiresAt','requestedAt']),
    inspectJourney:options=>journeyCall('inspect_authentication_journey',options,['journeyId']),
    stopJourney:options=>journeyCall('stop_authentication_journey',options,['journeyId','expectedEpoch']),
    resumeJourney:options=>journeyCall('resume_authentication_journey',options,['journeyId','expectedEpoch']),
    /** Contain the helper through Browser's existing cooperative takeover before
     * asking Auth to stop. A helper outage cannot prevent this Browser hold.
     * This is human-held control, not a per-agent lease or permission for input.
     * Pending effects remain original and are never replayed or auto-returned. */
    async interveneJourney(options){
      const allowed=['journeyId','expectedEpoch','taskId','browserId','expectedBrowserEpoch','reason','browser'];
      if(!options||Object.keys(options).some(key=>!allowed.includes(key))||
        ['journeyId','taskId','browserId','reason'].some(key=>typeof options[key]!=='string'||!options[key].trim())||
        !Number.isSafeInteger(options.expectedEpoch)||options.expectedEpoch<0||!Number.isSafeInteger(options.expectedBrowserEpoch)||options.expectedBrowserEpoch<0||typeof options.browser?.callTool!=='function')throw invalid();
      const {journeyId,expectedEpoch,taskId,browserId,expectedBrowserEpoch,reason,browser}=options;
      const reply=await browser.callTool('browser_control',{taskId,operation:'takeover',expectedEpoch:expectedBrowserEpoch,actor:callerTaskId,reason});
      let data;
      try{const raw=reply?.content?.find(block=>block.type==='text')?.text;if(typeof raw!=='string'||raw.length>1048576)throw 0;const envelope=JSON.parse(raw);if(reply.isError||envelope.success!==true)throw 0;data=envelope.data;}catch{throw Object.assign(Error('Browser takeover unconfirmed; inspect its original control before another action'),{code:'browser_control_takeover_unconfirmed'});}
      if(data?.taskId!==taskId||data.browserId!==browserId||data.control?.owner!=='human'||data.control.epoch!==expectedBrowserEpoch+1)throw Object.assign(Error('Browser takeover binding changed; inspect original control'),{code:'browser_control_takeover_unconfirmed'});
      const result={state:'browser_held',journeyId,taskId,browserId,control:data.control,retryAllowed:false};
      try{
        const journey=await client.call('stop_authentication_journey',{journeyId,expectedEpoch});
        if(journey?.journeyId!==journeyId||journey.state!=='stopped'||!Number.isSafeInteger(journey.control?.epoch)||journey.control.epoch<expectedEpoch)throw Object.assign(Error('Journey stop unconfirmed'),{code:'auth_journey_stop_unconfirmed'});
        return {...result,helperStop:'observed',journey};
      }catch(error){return {...result,helperStop:'unconfirmed',heldFor:typeof error?.code==='string'?error.code:'auth_journey_stop_unconfirmed'};}
    },
    /** Read-only IM/Mail proposals through the verified Auth SDK. This neither
     * grants authority nor invokes Auth credential use or a private receiver.
     * @param {{tenant:string,smsSuffix?:string,emailHint?:string,im?:{callTool:(request:any)=>Promise<any>},mail?:{callTool:(request:any)=>Promise<any>}} options */
    async discoverLoginChannels(options){
      if(typeof discoverLoginChannels!=='function')throw Object.assign(Error('Installed Auth SDK lacks channel discovery; use auth-receipts://guides/login-orchestration and repair the verified SDK installation'),{code:'auth_channel_discovery_unavailable'});
      return discoverLoginChannels(options);
    },
    /** Request only private login under the existing owner policy. @param {{idempotencyKey:string,sourceId:string,recordId:string,origin:string,targetId:string,purpose:string,expiresAt:number}} options */
    async requestLogin(options){
      if(!options||Object.keys(options).some(key=>!['idempotencyKey','sourceId','recordId','origin','targetId','purpose','expiresAt'].includes(key)))throw invalid();
      await requireOwner();return client.call('request_credential',{...options,operation:'login',mode:'private'});
    },
    /** Poll the original approval and submit private use only before an attempt exists. @param {{requestId:string}} options */
    async advanceLogin(options){
      if(!options||Object.keys(options).length!==1||typeof options.requestId!=='string'||!options.requestId)throw invalid();
      await requireOwner();const {requestId}=options;
      let request=bound(await client.call('inspect_credential_request',{requestId}),requestId);
      if(request.state==='pending')request=bound(await client.call('receive_credential_approval',{requestId}),requestId);
      if(request.state==='approved'&&!request.attemptId)request=bound(await client.call('use_credential',{requestId}),requestId);
      return request;
    },
    /** @param {string} operation @param {Record<string,unknown>} args */
    helper:(operation,args)=>client.call(operation,args),
    /**
     * Follow an existing owner-authority private attempt through MFA and identity
     * readback. Never fall back to legacy authentication or replace the client.
     * @param {{requestId:string,intervalMs?:number,maxObservations?:number,signal?:AbortSignal,onUpdate?:(summary:Record<string,unknown>)=>void|Promise<void>}} options
     */
    async followLogin(options){
      if(!options||Object.keys(options).some(key=>!['requestId','intervalMs','maxObservations','signal','onUpdate'].includes(key)))throw Object.assign(Error('Invalid login follow options'),{code:'auth_invalid_request'});
      await requireOwner();
      return followCredentialLogin({...options,client});
    },
  };
}
