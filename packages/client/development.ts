// Linux development only. Run with Node 24, an absolute generation binary,
// its reviewed SHA-256, then the original CLI arguments in an isolated home.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, readFileSync, realpathSync } from 'node:fs';
import { once } from 'node:events';
import { constants } from 'node:os';
import { basename, dirname, isAbsolute, join } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { formatContinueReply } from './continue-guidance.ts';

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

if (args.length !== 2 || args[0] !== 'mcp' || args[1] !== 'serve'
    || process.env.AGENT_BROWSER_SANITIZER_SOCKET !== undefined) {
  process.execve(binary, [binary, ...args], process.env);
} else {
  await runOrdinaryMcp(binary, args);
}

// Inherit stdin so the native owner handles requests, notifications and EOF.
// A connection owns one child. Only its public stdout is formatted here.
async function runOrdinaryMcp(binary: string, args: string[]): Promise<void> {
  const native = spawn(binary, args, { stdio: ['inherit', 'pipe', 'inherit'] });
  const closed = once(native, 'close') as Promise<[number | null, NodeJS.Signals | null]>;
  const signals: NodeJS.Signals[] = ['SIGHUP', 'SIGINT', 'SIGPIPE', 'SIGQUIT', 'SIGTERM'];
  const forward = (signal: NodeJS.Signals) => native.kill(signal);
  for (const signal of signals) process.on(signal, forward);
  let termination: NodeJS.Signals | null;
  try {
    const output = pipeline(native.stdout.setEncoding('utf8'), async function* (chunks: AsyncIterable<string>) {
      let pending = '';
      for await (const chunk of chunks) {
        pending += chunk;
        let newline = pending.indexOf('\n');
        while (newline >= 0) {
          yield formatContinueReply(pending.slice(0, newline)) + '\n';
          pending = pending.slice(newline + 1);
          newline = pending.indexOf('\n');
        }
      }
      // Preserve an interrupted frame as-is.
      if (pending) yield pending;
    }, process.stdout, { end: false }).catch((error: NodeJS.ErrnoException) => {
      native.kill(error.code === 'EPIPE' ? 'SIGPIPE' : 'SIGTERM');
      return error;
    });
    const [[code, signal], outputFailure] = await Promise.all([closed, output]);
    if (outputFailure && outputFailure.code !== 'EPIPE') throw outputFailure;
    termination = outputFailure ? 'SIGPIPE' : signal;
    process.exitCode = termination ? 128 + constants.signals[termination] : code ?? 1;
  } finally {
    for (const signal of signals) process.off(signal, forward);
  }
  if (termination) process.kill(process.pid, termination);
}
