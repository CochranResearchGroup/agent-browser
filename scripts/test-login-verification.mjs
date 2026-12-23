import assert from 'node:assert/strict';
import {test} from 'node:test';
import {createLoginVerifier} from '../packages/client/src/login-verification.js';

const binding={taskId:'browser-task',profileId:'profile-1',browserId:'browser-1',tabId:'tab-1',targetId:'target-1',origin:'https://accounts.example.test'};
const input={requestId:'request-1',attemptId:'attempt-1',binding,applicationOrigin:'https://app.example.test',expectedAccount:'intended@example.test'};
function fixture() {
  const request={requestId:'request-1',attemptId:'attempt-1',clientId:'client-1',taskId:'caller-1',targetId:'browser-task',origin:binding.origin,state:'completed',operation:'login',mode:'private'};
  let access={...binding,state:'unverified',accountMatched:false,evidenceRef:'app-proof-1',applicationOrigin:input.applicationOrigin};
  let completion={requestId:'request-1',state:'completed',completion:{outcome:'succeeded',evidenceAuthority:'caller_observed',actor:{clientId:'client-1',taskId:'caller-1'},returnId:'return-1',observation:{applicationOrigin:input.applicationOrigin,accountEvidence:'account-proof-1',evidenceRefs:['app-proof-1']}},receivingSettlement:{status:'settled',privacy:'retained'}};
  const client={async call(operation,args) {
    assert.equal(args.requestId,'request-1');
    if(operation==='inspect_credential_request')return structuredClone(request);
    if(operation==='inspect_authentication_completion')return structuredClone(completion);
    throw Error('Unexpected effect operation: '+operation);
  }};
  const verifyAccess=async context=>{
    assert.equal(context.expectedAccount,input.expectedAccount);
    assert.deepEqual(context.binding,binding);
    return structuredClone(access);
  };
  return {request,client,verifyAccess,set access(value){access=value;},get access(){return access;},set completion(value){completion=value;},get completion(){return completion;}};
}

test('closed source tickets and completed Auth bookkeeping do not prove application access',async()=>{
  const f=fixture();
  const verifier=createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'});
  const result=await verifier.verify({...input,trackerState:'closed',sourceTests:'passed'});
  assert.equal(result.outcome,'incomplete');
  assert.equal(result.category,'verification_incomplete');
  assert.equal(result.qualification.applicationAccess,'unverified');
});

test('org-required access cannot succeed without independent organization match',async()=>{
  const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
  const verifier=createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'});
  assert.equal((await verifier.verify({...input,expectedOrganization:'intended-org'})).outcome,'incomplete');
  f.access={...f.access,organizationMatched:true};
  assert.equal((await verifier.verify({...input,expectedOrganization:'intended-org'})).outcome,'verified');
});

test('filled forms, chooser, provider-only success and wrong account stay incomplete',async()=>{
  for (const patch of [
    {state:'filled',accountMatched:true},
    {state:'remembered_account',accountMatched:true},
    {state:'technical_error',accountMatched:true},
    {state:'verified',accountMatched:false},
    {state:'verified',accountMatched:true,applicationOrigin:binding.origin},
    {state:'verified',accountMatched:true,tabId:'foreign-tab'},
  ]) {
    const f=fixture();f.access={...f.access,...patch};
    const result=await createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
    assert.equal(result.outcome,'incomplete');
  }
});

test('owner bookkeeping cannot substitute for proof and must refer to original evidence',async()=>{
  for (const patch of [
    {outcome:'unresolved'},
    {outcome:'failed'},
    {actor:{taskId:'foreign-caller',clientId:'client-1'}},
    {actor:{taskId:'caller-1',clientId:'foreign-client'}},
    {observation:{applicationOrigin:input.applicationOrigin,accountEvidence:'account-proof-1',evidenceRefs:['old-proof']}},
    {observation:{applicationOrigin:binding.origin,accountEvidence:'account-proof-1',evidenceRefs:['app-proof-1']}},
  ]) {
    const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
    f.completion={...f.completion,completion:{...f.completion.completion,...patch}};
    const result=await createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
    assert.equal(result.outcome,'incomplete');
    assert.equal(result.qualification.applicationAccess,'verified');
  }
});

test('independently verified account and original owner completion produce verified access',async()=>{
  const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
  const result=await createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
  assert.equal(result.outcome,'verified');
  assert.equal(result.category,'verified_access');
  assert.deepEqual(result.evidenceReferences,['app-proof-1','return-1']);
  assert.deepEqual(result.qualification,{applicationAccess:'verified',authCompletion:'caller_observed',installation:'unverified',otherLoginPaths:'unverified'});
  assert.equal(result.receivingSettlement,'settled');
});

test('receiver settlement hold does not erase independently verified application access',async()=>{
  const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
  f.completion={...f.completion,receivingSettlement:{status:'held',reason:'receiver_unavailable'}};
  const result=await createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
  assert.equal(result.outcome,'verified');
  assert.equal(result.receivingSettlement,'held');
});

test('changed request or browser binding cannot verify and no raw identity is emitted',async()=>{
  const f=fixture();f.access={...f.access,state:'verified',accountMatched:true,account:'intended@example.test',page:'PRIVATE_PAGE',cookie:'PRIVATE_COOKIE'};
  const client={async call(operation,args){const value=await f.client.call(operation,args);if(operation==='inspect_authentication_completion')f.request.attemptId='another-attempt';return value;}};
  const result=await createLoginVerifier({client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
  assert.equal(result.outcome,'incomplete');
  assert.equal(result.category,'request_binding_unverified');
  assert.equal(JSON.stringify(result).includes('intended@example.test'),false);
  assert.equal(JSON.stringify(result).includes('PRIVATE_'),false);
});

test('Auth completion read failure reports the gap without inventing provider failure',async()=>{
  const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
  const client={async call(operation,args){if(operation==='inspect_authentication_completion')throw Error('private transport detail');return f.client.call(operation,args);}};
  const result=await createLoginVerifier({client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
  assert.equal(result.outcome,'incomplete');
  assert.equal(result.category,'verification_unavailable');
  assert.equal(result.qualification.applicationAccess,'verified');
  assert.equal(JSON.stringify(result).includes('private transport detail'),false);
});

test('verification retains owner failure identity and distinguishes application helper failure',async()=>{
 const f=fixture();f.access={...f.access,state:'verified',accountMatched:true};
 const base=f.client.call;const failure={code:'auth_not_authorized',occurrenceId:'auth-verification-760',recommendedAction:'Inspect original owner enrollment'};
 f.client.call=async(operation,args)=>{if(operation==='inspect_authentication_completion')throw Object.assign(Error('Owner denied'),{code:failure.code,failure});return base(operation,args)};
 const owner=await createLoginVerifier({client:f.client,verifyAccess:f.verifyAccess,callerTaskId:'caller-1'}).verify(input);
 assert.equal(owner.failure,failure);assert.equal(owner.dependencyFailure.component,'auth_owner');assert.equal(owner.dependencyFailure.occurrenceId,failure.occurrenceId);
 const app=await createLoginVerifier({client:fixture().client,verifyAccess:async()=>{throw Object.assign(Error('Application helper failed'),{code:'auth_unavailable'})},callerTaskId:'caller-1'}).verify(input);
 assert.equal(app.dependencyFailure.component,'application_verifier');assert.equal(app.clientRecovery.code,'client_application_verification_unavailable');assert.equal(app.failure,undefined);
});

import {createProviderAccessReader} from '../packages/client/src/provider-access.js';

for (const [provider,origin] of [['google','https://accounts.google.com'],['microsoft','https://login.microsoftonline.com'],['microsoft','https://login.live.com']]) {
  test(provider+' verifies a pinned application guide after '+origin,async()=>{
    const f=fixture();
    const context={...input,binding:{...binding,origin},expectedOrganization:'workspace'};
    f.request.origin=origin;
    const guideDigest='a'.repeat(64);
    const target={...binding,origin:input.applicationOrigin};
    let calls=0, drift=false;
    const result={...binding,schemaVersion:'agent-browser.routine-result.v1',routine:'verify_login',
      status:'completed',reasonCode:'authenticated',effectState:'no_effect',guideId:'app',guideDigest,
      accountVerified:true,organizationVerified:true,observationElapsedMs:2};
    const verifyAccess=createProviderAccessReader({
      provider,guideId:'app',guideDigest,applicationOrigin:input.applicationOrigin,
      readTarget:async()=>({...target}),
      callTool:async(name,args)=>{
        calls++;
        assert.equal(name,'browser_command');
        assert.deepEqual(args,{taskId:binding.taskId,action:'playbook',params:{operation:'verify_login',
          guideId:'app',accountRef:input.expectedAccount,organizationRef:'workspace'}});
        if(drift)target.targetId='other';
        return {content:[{type:'text',text:JSON.stringify({success:true,data:result})}]};
      },
      recordEvidence:async()=> 'app-proof-1'
    });
    const verifier=createLoginVerifier({client:f.client,callerTaskId:'caller-1',verifyAccess});
    assert.equal((await verifier.verify(context)).outcome,'verified');
    await assert.rejects(verifyAccess({...context,binding:{...binding,origin:origin+'.example'}}));
    assert.equal(calls,1);
    for(const patch of [{organizationVerified:false},{accountVerified:false},{guideDigest:'b'.repeat(64)},
      {tabId:'other'},{status:'waiting'},{reasonCode:'origin_mismatch'}]){
      const prior={...result};
      Object.assign(result,patch);
      assert.equal((await verifier.verify(context)).qualification.applicationAccess,'unverified');
      Object.assign(result,prior);
    }
    drift=true;
    assert.equal((await verifier.verify(context)).qualification.applicationAccess,'unverified');
  });
}

test('an identity provider sign-in origin cannot serve as application evidence', () => {
  const signInOrigins = [
    'https://accounts.google.com',
    'https://login.microsoftonline.com',
    'https://login.live.com',
    'https://login.microsoft.com',
  ];
  for (const provider of ['google', 'microsoft']) {
    for (const applicationOrigin of signInOrigins) {
      assert.throws(() => createProviderAccessReader({
        provider, applicationOrigin, guideId: 'app', guideDigest: 'a'.repeat(64),
        callTool: async () => assert.fail('must reject before reading a page'),
      }), /invalid_provider_configuration/, provider + ' with ' + applicationOrigin);
    }
  }
});
