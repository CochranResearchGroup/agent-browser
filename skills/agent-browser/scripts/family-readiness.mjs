import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { evaluateReadiness, requireValid } from './family-readiness-core.mjs';
export { evaluateReadiness } from './family-readiness-core.mjs';

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    requireValid(process.argv.length === 2, 'invalid_arguments');
    let packet;
    try {
      packet = JSON.parse(readFileSync(0, 'utf8'));
    } catch {
      throw new Error('invalid_json');
    }
    console.log(JSON.stringify(evaluateReadiness(packet)));
  } catch (error) {
    console.log(JSON.stringify({ status: 'invalid_input', code: error.message }));
    process.exitCode = 2;
  }
}
