import {connectHostedAuthHelper} from '../packages/client/src/hosted-auth-helper.js';

async function observeOriginalLogin() {
  const auth = await connectHostedAuthHelper();
  const channels: Record<string, unknown> = await auth.discoverLoginChannels({tenant: 'fixture', smsSuffix: '2428', im: {async callTool(request) {return {structuredContent: {accounts: []}, request};}}});
  void channels;
  const journey = await auth.beginJourney({idempotencyKey:'one',websiteOrigin:'https://example.test',account:'personal',targetId:'target',purpose:'Login',requestedAt:Date.now()});
  await auth.inspectJourney({journeyId:journey.journeyId});
  await auth.interveneJourney({journeyId:journey.journeyId,expectedEpoch:0,taskId:'task',browserId:'browser',expectedBrowserEpoch:0,reason:'Correct helper',browser:{async callTool(){return {};}}});
  const result = await auth.followLogin({requestId: 'synthetic-original'});
  const authentication: Record<string, unknown> | undefined = result.authentication;
  return authentication?.method;
}
void observeOriginalLogin;
