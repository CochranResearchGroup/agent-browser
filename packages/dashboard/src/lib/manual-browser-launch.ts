import { dashboardResponseFailureError, responseFailureMetadata } from "./response-failure.ts";
import type { BrowserBuildEvidence } from '@/components/browser-build-picker';
export type ManualProfile = {id:string;name:string;mode?:'cdp'|'cdp_free';family?:string;version?:string;buildId?:string;activeTaskCount:number;canShareTabs:boolean;accountLabels?:string[];taskId?:string;sessionName?:string;browserId?:string;tabId?:string};
export type ManualBrowserCatalog = {schemaVersion:'agent-browser.workspace-browser-catalog.v1';builds:BrowserBuildEvidence[];profiles:ManualProfile[]};
export type ManualBrowserOpened = {schemaVersion:'agent-browser.workspace-browser-launch.v1';operationId:string;state:'ready';warning?:string;initialNavigation?:'unconfirmed';taskId:string;sessionName:string;profileId:string;browserId:string;tabId:string};
export type ManualBrowserIntent = {operationId:string;profileMode:'disposable'|'persistent'|'existing';profileId?:string;profileName?:string;mode:'cdp'|'cdp_free';url:string;leaveOpen?:boolean;confirmProfileBuildChange?:boolean;buildSelection:BrowserBuildEvidence['selection']};
export class ManualBrowserLaunchRefusal extends Error {buildUnavailable = false;}
export class ManualBrowserLaunchNotRecorded extends Error {}
const endpoint='/api/dashboard/browser-launch';
const inventoryKey = 'agent-browser-installed-builds.v1';
/** Save only host inventory. Profile choices remain scoped to the authenticated request. */
export function knownManualBuilds(): BrowserBuildEvidence[] {
  try {
    const builds: unknown = JSON.parse(localStorage.getItem(inventoryKey) ?? '[]');
    return Array.isArray(builds) ? builds.filter(b => b && typeof b.id === 'string' && b.available && typeof b.selection?.expectedSha256 === 'string') : [];
  } catch { return []; }
}

export function rememberManualBuilds(builds: BrowserBuildEvidence[]) {
  try { localStorage.setItem(inventoryKey, JSON.stringify(builds)); } catch { /* Private browsing may disable storage. */ }
}

export async function loadManualBrowserCatalog(part?: 'builds' | 'profiles'):Promise<ManualBrowserCatalog>{
 const r=await fetch(part ? endpoint+'?part='+part : endpoint,{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(15000)});const p=await r.json();
 if(!r.ok||p.success!==true||responseFailureMetadata(p)||p.data?.schemaVersion!=='agent-browser.workspace-browser-catalog.v1'||!Array.isArray(p.data.builds)||!Array.isArray(p.data.profiles))throw dashboardResponseFailureError(p,'browser_choices_unconfirmed');
 return p.data;
}
export async function openManualBrowser(intent:ManualBrowserIntent):Promise<ManualBrowserOpened>{
 const r=await fetch(endpoint,{method:'POST',credentials:'same-origin',headers:{'Content-Type':'application/json'},signal:AbortSignal.timeout(60000),body:JSON.stringify(intent)});return readOpened(r,intent.operationId);
}
export async function inspectManualBrowserLaunch(operationId:string):Promise<ManualBrowserOpened>{
 const r=await fetch(endpoint+'?operationId='+encodeURIComponent(operationId),{credentials:'same-origin',cache:'no-store',signal:AbortSignal.timeout(15000)});return readOpened(r,operationId);
}
async function readOpened(r: Response, id: string): Promise<ManualBrowserOpened> {
  const p = await r.json();
  const d = p.data;
  if (!r.ok && (p.error === 'workspace_launch_operation_not_recorded' || p.error === 'workspace_launch_unknown: inspect the original request; no creation replay is permitted')) {
    throw new ManualBrowserLaunchNotRecorded('The owner has no record of the launch yet.');
  }
  if (!r.ok && p.outcome === 'refused_no_effect') {
    const cause = typeof p.error === 'string'
      ? p.error.replace(/^workspace_launch_refused_no_effect:\s*/, '').replaceAll('_', ' ')
      : 'The browser service refused this launch.';
    const error = Object.assign(new ManualBrowserLaunchRefusal(), dashboardResponseFailureError(p,'manual_browser_launch_refused_no_effect'));
    error.message = `No browser was created. ${cause}`;
    error.buildUnavailable = typeof p.error === 'string' && /browser_build_(?:unavailable|changed)/.test(p.error);
    throw error;
  }
  if (!r.ok || p.success !== true || responseFailureMetadata(p) ||
      d?.schemaVersion !== 'agent-browser.workspace-browser-launch.v1' ||
      d.operationId !== id || d.state !== 'ready' ||
      ['taskId','sessionName','profileId','browserId','tabId'].some(k => typeof d[k] !== 'string' || !d[k])) {
    throw dashboardResponseFailureError(p, 'manual_browser_launch_unconfirmed_inspect_original');
  }
  return d;
}
