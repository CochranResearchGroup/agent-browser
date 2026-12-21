import type {CallTool} from './playbooks.js';
import type {LoginVerifierOptions} from './login-verification.js';
import type {SavedLoginBinding} from './native-saved-login.js';

export interface ProviderAccessOptions {
  provider: 'google' | 'microsoft';
  applicationOrigin: string;
  guideId: string;
  guideDigest: string;
  callTool: CallTool;
  /** Independently observe the current task target without navigating. */
  readTarget(taskId: string): Promise<SavedLoginBinding & {origin: string}>;
  /** Return the private evidence reference shared with owner completion. */
  recordEvidence(proof: SavedLoginBinding & {
    requestId: string; attemptId: string; applicationOrigin: string; guideDigest: string;
  }): Promise<string>;
}
export function createProviderAccessReader(options: ProviderAccessOptions): LoginVerifierOptions['verifyAccess'];
