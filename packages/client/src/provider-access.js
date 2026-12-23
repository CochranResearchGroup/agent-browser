// @ts-check
import {createPlaybookClient} from './playbooks.js';

const providers = new Map([
  ['google', ['https://accounts.google.com']],
  ['microsoft', ['https://login.microsoftonline.com', 'https://login.live.com']],
]);
const providerSignInOrigins = new Set([...providers.values()].flat().concat('https://login.microsoft.com'));
const fields = /** @type {const} */ (['taskId', 'browserId', 'profileId', 'tabId']);

/** Read the requesting application after same-target Google or Microsoft SSO.
 * A provider redirect cannot establish application access. No navigation or credential input.
 * @param {import('./provider-access.js').ProviderAccessOptions} options
 * @returns {import('./login-verification.js').LoginVerifierOptions['verifyAccess']}
 */
export function createProviderAccessReader({
  provider, applicationOrigin, guideId, guideDigest, callTool, readTarget, recordEvidence,
}) {
  const origins = providers.get(provider);
  if (!origins || providerSignInOrigins.has(applicationOrigin) || !guideId || !/^[a-f0-9]{64}$/.test(guideDigest) ||
      !applicationOrigin.startsWith('https://') || new URL(applicationOrigin).origin !== applicationOrigin) {
    throw new Error('invalid_provider_configuration');
  }
  const browser = createPlaybookClient(callTool);
  return async ({binding, requestId, attemptId, expectedAccount, expectedOrganization, applicationOrigin: app}) => {
    if (!origins.includes(binding.origin) || app !== applicationOrigin || !expectedOrganization) {
      throw new Error('provider_binding_mismatch');
    }
    const {taskId, browserId, profileId, tabId, targetId} = binding;
    const checkTarget = async () => {
      const observed = await readTarget(taskId);
      if (observed.origin !== app || observed.targetId !== targetId ||
          !fields.every(key => observed[key] === binding[key])) {
        throw new Error('application_target_changed');
      }
    };
    await checkTarget();
    const result = await browser.verifyLogin({
      taskId, guideId, accountRef: expectedAccount, organizationRef: expectedOrganization,
    });
    await checkTarget();
    const target = {taskId, browserId, profileId, tabId, targetId, applicationOrigin};
    const matched = result.schemaVersion === 'agent-browser.routine-result.v1' &&
      result.routine === 'verify_login' && result.effectState === 'no_effect' &&
      result.guideId === guideId && result.guideDigest === guideDigest &&
      result.status === 'completed' && result.reasonCode === 'authenticated' &&
      result.accountVerified === true && result.organizationVerified === true &&
      fields.every(key => result[key] === binding[key]);
    return {...target, state: matched ? 'verified' : 'unverified',
      accountMatched: matched, organizationMatched: matched,
      evidenceRef: matched ? await recordEvidence({...target, requestId, attemptId, guideDigest}) : ''};
  };
}
