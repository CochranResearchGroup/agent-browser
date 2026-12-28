// Linux development only. Run with Node 24, an absolute generation binary,
// its reviewed SHA-256, then the original CLI arguments in an isolated home.
import { createHash } from 'node:crypto';
import { createReadStream, readFileSync, realpathSync } from 'node:fs';
import { basename, dirname, isAbsolute, join } from 'node:path';

if (process.env.AGENT_BROWSER_RUNTIME_ENVIRONMENT !== 'development'
    || !process.env.HOME || !process.env.AGENT_BROWSER_HOME || !process.env.AGENT_BROWSER_SOCKET_DIR) {
  throw new Error('Expected a development environment');
}
const [, , binary, pin, ...args] = process.argv;
if (!process.execve || process.platform !== 'linux' || !binary || !isAbsolute(binary)
    || realpathSync(binary) !== binary || basename(binary) !== 'agent-browser'
    || !/^[a-f0-9]{64}$/.test(pin)) {
  throw new Error('Expected a pinned native development executable');
}
const generation = dirname(dirname(binary));
const manifest = JSON.parse(readFileSync(join(generation, 'generation.json'), 'utf8'));
if (manifest.schemaVersion !== 'agent-browser.development-runtime.v1'
    || manifest.environment !== 'development' || manifest.version !== '0.28.0'
    || manifest.generationId !== basename(generation)
    || manifest.sha256 !== pin) {
  throw new Error('Incompatible development generation');
}
const hash = createHash('sha256');
let first = true;
for await (const chunk of createReadStream(binary)) {
  if (first && (chunk.length < 4 || chunk.readUInt32BE(0) !== 0x7f454c46)) {
    throw new Error('Expected a native ELF executable');
  }
  first = false;
  hash.update(chunk);
}
if (first || hash.digest('hex') !== pin) {
  throw new Error('Invalid native development executable');
}

process.execve(binary, [binary, ...args], process.env);
