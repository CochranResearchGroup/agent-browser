import { evaluateServiceTab } from '../packages/client/src/service-request.js';

const mainMenuUrl = 'https://iastate.illiad.oclc.org/illiad/';
const providerOrigins = ['https://login.microsoftonline.com', 'https://login.iastate.edu', 'https://login.openathens.net'];
const blankChecks = () => ({ institution: false, account: false, resource: false });

/**
 * Observe the existing, authorized ILLiad tab through its Service lease.
 * The requested resource is Main Menu. No navigation or page input is sent.
 */
export async function readIsuIlliadMainMenu({
  baseUrl, fetch, signal, serviceName, agentName, taskName, serviceTabHandle, expectedAccount,
}) {
  const netId = typeof expectedAccount === 'string'
    ? /^([a-z0-9][a-z0-9._-]*)@iastate\.edu$/i.exec(expectedAccount)?.[1]?.toLowerCase()
    : undefined;
  if (!netId || expectedAccount !== expectedAccount.trim() ||
      serviceTabHandle?.valid !== true || !serviceTabHandle.tabId || !serviceTabHandle.targetId ||
      !serviceTabHandle.profileId) {
    return { outcome: 'invalid_binding', checks: blankChecks() };
  }

  const script = `(${observeMainMenu.toString()})(${JSON.stringify(mainMenuUrl)}, ${JSON.stringify(netId)})`;
  let response;
  try {
    response = await evaluateServiceTab({
      baseUrl, fetch, signal, serviceName, agentName, taskName, serviceTabHandle,
      script, timeoutMs: 5000, maxReturnBytes: 256,
    });
  } catch {
    return { outcome: 'observation_unavailable', checks: blankChecks() };
  }
  const view = response.data;
  if (response.success !== true || view?.action !== 'evaluate' || view.ok !== true ||
      view.resultTruncated !== false || view.targetId !== serviceTabHandle.targetId ||
      view.tabId !== serviceTabHandle.tabId || view.profileId !== serviceTabHandle.profileId) {
    return { outcome: 'observation_unavailable', checks: blankChecks() };
  }

  const observation = view.result;
  let origin;
  try {
    origin = new URL(view.url).origin;
  } catch {
    return { outcome: 'observation_unavailable', checks: blankChecks() };
  }
  if (providerOrigins.includes(origin) && observation?.institution === false) {
    return { outcome: 'application_return_pending', checks: blankChecks() };
  }
  const institution = origin === new URL(mainMenuUrl).origin && observation?.institution === true;
  const checks = {
    institution,
    account: institution && observation?.account === 'matched',
    resource: institution && view.url === mainMenuUrl && observation?.resource === true,
  };
  if (checks.institution && checks.account && checks.resource) return { outcome: 'verified', checks };
  if (institution && observation?.account === 'other') return { outcome: 'account_mismatch', checks };
  return { outcome: 'access_unverified', checks };
}

// These checks use the Iowa State ILLiad navigation and Profile disclosure
// documented by Scrapaper. Only enums and booleans cross the page boundary.
function observeMainMenu(mainMenuUrl, netId) {
  const institution = location.origin === new URL(mainMenuUrl).origin;
  if (!institution) return { institution: false };
  const result = { institution, account: 'unverified', resource: false };
  if (location.href !== mainMenuUrl) return result;

  function visible(element) {
    return element.getClientRects().length > 0 && getComputedStyle(element).visibility === 'visible';
  }
  function uniqueLink(scope, label, path) {
    const matches = [...scope.querySelectorAll('a')].filter(link =>
      visible(link) && link.innerText.trim().toLowerCase() === label);
    return matches.length === 1 && matches[0].href === mainMenuUrl + path ? matches[0] : null;
  }

  const navs = document.querySelectorAll('nav');
  if (navs.length !== 1) return result;
  const nav = navs[0];
  result.resource = Boolean(uniqueLink(nav, 'main menu', 'illiad.dll?Action=10&Form=10'));
  const profile = uniqueLink(nav, 'profile', '#');
  if (!uniqueLink(nav, 'logoff', 'illiad.dll?Action=99') ||
      profile?.getAttribute('aria-expanded') !== 'true') return result;

  const disclosure = profile.closest('li');
  if (!disclosure) return result;
  const accountSettings = [...disclosure.querySelectorAll('a')].filter(link =>
    visible(link) && link.href === mainMenuUrl + 'illiad.dll?Action=10&Form=81');
  if (accountSettings.length !== 1) return result;
  const identities = disclosure.innerText.split('\n').map(label => label.trim().toLowerCase())
    .filter(label => label.startsWith('logged in as '));
  const identity = identities.length === 1 &&
    /^logged in as ([a-z0-9][a-z0-9._-]*)$/.exec(identities[0]);
  if (identity) result.account = identity[1] === netId ? 'matched' : 'other';
  return result;
}
