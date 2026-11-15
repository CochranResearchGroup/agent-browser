export type AuthOperationContext={
  operationId:string;
  recoveryId:string;
  binding:{taskId:string;browserId:string;profileId:string;tabId:string;origin:string;controlGeneration:string};
};
export type AuthenticationJourneyIntent={idempotencyKey:string;delegationId?:string;websiteOrigin:string;account:string;targetId:string;purpose:string;expiresAt?:number;requestedAt?:number};
export type AuthenticationJourneyControl={journeyId:string;expectedEpoch:number};
export interface OwnerAuthHelper {
  /** Auth owns orchestration and current policy. These retain the same journey. */
  beginJourney(options:AuthenticationJourneyIntent):Promise<Record<string,any>>;
  inspectJourney(options:{journeyId:string}):Promise<Record<string,any>>;
  stopJourney(options:AuthenticationJourneyControl):Promise<Record<string,any>>;
  resumeJourney(options:AuthenticationJourneyControl):Promise<Record<string,any>>;
  /** Browser takeover precedes Auth stop, so unavailable Auth cannot veto the hold.
   * Never returns Browser control automatically or replays unresolved input. */
  interveneJourney(options:AuthenticationJourneyControl & {taskId:string;browserId:string;expectedBrowserEpoch:number;reason:string;browser:{callTool(name:string,args:Record<string,unknown>):Promise<any>}}):Promise<{
    state:'browser_held';journeyId:string;taskId:string;browserId:string;control:Record<string,any>;retryAllowed:false;
    helperStop:'observed'|'unconfirmed';journey?:Record<string,any>;heldFor?:string;
  }>;
  /** Destination proposals only; no credential-use authority or live binding. */
  discoverLoginChannels(options:{tenant:string;smsSuffix?:string;emailHint?:string;im?:{callTool(request:{name:string;arguments:Record<string,unknown>}):Promise<unknown>};mail?:{callTool(request:{name:string;arguments:Record<string,unknown>}):Promise<unknown>}}):Promise<Record<string,unknown>>;
  callerTaskId:string;
  installation:{product:'auth-receipts';contractVersion:1;identity:string;sourceRevision:string};
  requestLogin(options:{idempotencyKey:string;sourceId:string;recordId:string;origin:string;targetId:string;purpose:string;expiresAt:number}):Promise<Record<string,any>>;
  advanceLogin(options:{requestId:string}):Promise<Record<string,any>>;
  /** Follow original private custody; no credential input or legacy fallback. */
  followLogin(options:{requestId:string;intervalMs?:number;maxObservations?:number;signal?:AbortSignal;onUpdate?:(summary:Record<string,unknown>)=>void|Promise<void>}):Promise<{
    request?:Record<string,any>;
    challenge?:Record<string,any>;
    /** Read-only factor observation bound by Auth to the original login. */
    authentication?:Record<string,unknown>;
    followState:'completed'|'failed'|'held'|'timed_out'|'aborted';
    heldFor?:string;
  }>;
  helper(operation:string,args:Record<string,unknown>):Promise<Record<string,any>>;
}
/** Connect the genuine current Codex caller to the verified standalone Auth SDK. */
export function connectHostedAuthHelper(options?:{installationRoot?:string;discoveryFile?:string}):Promise<OwnerAuthHelper>;
/** Connect an explicitly enrolled service consumer. Auth validates its exact
 * operation/recovery/browser binding. No Codex caller or discovery fallback. */
export function connectEnrolledAuthHelper(options:{installationRoot?:string;discoveryFile:string;operationContext:AuthOperationContext}):Promise<OwnerAuthHelper>;
