import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const entry = fileURLToPath(new URL('./development.ts', import.meta.url));
const [binary, digest] = [process.env.M1_BINARY, process.env.M1_DIGEST];
assert.ok(binary && digest, 'Set M1_BINARY and M1_DIGEST to a reviewed development generation');
const home = mkdtempSync(join(tmpdir(), 'm1-cli-'));
after(() => rmSync(home, { recursive: true, force: true }));
const isolated = {
  PATH: process.env.PATH, HOME: home, AGENT_BROWSER_RUNTIME_ENVIRONMENT: 'development',
  AGENT_BROWSER_HOME: join(home, '.agent-browser'), AGENT_BROWSER_SOCKET_DIR: join(home, 's'),
};
const run = (args, options = {}) => spawnSync(process.execPath, [entry, binary, digest, ...args], {
  env: isolated, encoding: 'utf8', timeout: 15000, ...options,
});

test('development entry preserves native version output', () => {
  const actual = run(['--version']);
  assert.equal(actual.status, 0, actual.stderr);
  assert.equal(actual.stdout, 'agent-browser 0.28.0\n');
  assert.equal(actual.stderr, '');
});

test('rejects a mismatched pin or a recursive target before dispatch', () => {
  for (const [path, sha] of [[binary, '0'.repeat(64)], [entry, digest]]) {
    const result = spawnSync(process.execPath, [entry, path, sha, '--version'], { env: isolated, encoding: 'utf8', timeout: 5000 });
    assert.equal(result.status, 1);
    assert.equal(result.stdout, '');
    assert.match(result.stderr, /development (generation|executable)/);
  }
});

test('requires explicit state and socket isolation', () => {
  const result = run(['--version'], { env: { ...isolated, AGENT_BROWSER_SOCKET_DIR: '' } });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /development environment/);
});

test('refuses to run outside a development environment', () => {
  const result = run(['--version'], { env: { ...isolated, AGENT_BROWSER_RUNTIME_ENVIRONMENT: 'production' } });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /development environment/);
});

test('supervised MCP keeps its restricted catalog, denies Continue and exits on EOF', () => {
  const input = [
    { id: 1, method: 'tools/list' },
    { id: 2, method: 'tools/call', params: { name: 'browser_continue', arguments: { taskId: 'absent' } } },
  ].map(request => JSON.stringify({ jsonrpc: '2.0', ...request }) + '\n').join('');
  const env = { ...isolated, AGENT_BROWSER_SANITIZER_SOCKET: '/dev/null/no-socket' };
  const actual = run(['mcp', 'serve'], { input, env });
  const direct = spawnSync(binary, ['mcp', 'serve'], { input, env, encoding: 'utf8', timeout: 15000 });
  assert.equal(actual.status, 0, actual.stderr);
  assert.equal(actual.stdout, direct.stdout);
  const [catalog, refusal] = actual.stdout.trim().split('\n').map(line => JSON.parse(line));
  const tools = catalog.result.tools.map(tool => tool.name);
  assert.ok(tools.includes('sanitizer_status'));
  assert.ok(!tools.includes('browser_continue'));
  assert.equal(refusal.result.isError, true);
  assert.equal(refusal.result.structuredContent.code, 'sanitizer_withheld');
});

test('ordinary CLI errors preserve the native exit status and streams', () => {
  const args = ['--invalid-m1-option'];
  const direct = spawnSync(binary, args, { env: isolated, encoding: 'utf8', timeout: 15000 });
  const actual = run(args);
  assert.ok(direct.status > 0);
  assert.equal(actual.status, direct.status);
  assert.equal(actual.stdout, direct.stdout);
  const normalize = text => text.replace(/occurrence=[a-f0-9-]{36}/, 'occurrence=<id>');
  assert.equal(normalize(actual.stderr), normalize(direct.stderr));
});

test('MCP shutdown by signal stays visible to the caller', { timeout: 15000 }, async t => {
  const child = spawn(process.execPath, [entry, binary, digest, 'mcp', 'serve'], { env: isolated });
  t.after(() => child.kill());
  const exited = new Promise((resolve, reject) => {
    child.once('error', reject);
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
  child.stdout.once('data', () => child.kill('SIGTERM'));
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }) + '\n');
  assert.deepEqual(await exited, { code: null, signal: 'SIGTERM' });
});

test('ordinary MCP preserves notifications, JSON-RPC errors, exact IDs and EOF', () => {
  const input = [
    '{"jsonrpc":"2.0","method":"notifications/initialized"}',
    '{"jsonrpc":"2.0","id":18446744073709551615,"method":"ping"}',
    '{"jsonrpc":"2.0","id":"catalog","method":"tools/list"}',
    '{"jsonrpc":"2.0","id":"delegated-error","method":"absent"}',
  ].join('\n') + '\n';
  const actual = run(['mcp', 'serve'], { input });
  const direct = spawnSync(binary, ['mcp', 'serve'], { input, env: isolated, encoding: 'utf8', timeout: 15000 });
  assert.equal(actual.status, 0, actual.stderr);
  assert.equal(actual.status, direct.status);
  assert.equal(actual.stdout, direct.stdout);
  assert.match(actual.stdout, /"id":18446744073709551615,/);
  assert.equal(actual.stdout.trimEnd().split('\n').length, 3);
});

test('a caller closing stdout observes the same SIGPIPE as native MCP', () => {
  const compare = spawnSync('/usr/bin/python3', ['-I', '-c', `
import os, signal, subprocess, sys

node, entry, native, pin = sys.argv[1:]
for command in ([native], [node, entry, native, pin]):
    read_end, write_end = os.pipe()
    os.close(read_end)
    with os.fdopen(write_end, 'wb') as output:
        result = subprocess.run(
            [*command, 'mcp', 'serve'], stdout=output, stderr=subprocess.PIPE,
            input=b'{"jsonrpc":"2.0","id":1,"method":"ping"}\\n', timeout=10,
        )
    assert result.returncode == -signal.SIGPIPE, (result.returncode, result.stderr)
`, process.execPath, entry, binary, digest], { env: isolated, encoding: 'utf8', timeout: 15000 });
  assert.equal(compare.status, 0, compare.stderr);
});

test('Continue changes only the successful original-process intervention guidance', async () => {
  const { formatContinueReply } = await import('./continue-guidance.ts');
  const data = {
    taskId: 'fixture',
    status: 'intervention_required',
    reason: 'original_process_unverified_or_lost',
    nextAction: 'inspect_original_operations_and_choose_explicit_recovery_without_replay',
    recovery: {
      arguments: { operation: 'status', taskId: 'fixture' },
      tool: 'browser_reconnect',
      resumeCondition: 'native guidance',
      freshFacadeCommand: { executable: 'agent-browser', args: ['--json', 'mcp', 'host-reconnect', 'fixture', 'status'] },
    },
  };
  function response(payload, isError = false) {
    const text = JSON.stringify(payload, null, 2).replace('"operationRef": 0', '"operationRef": 18446744073709551615');
    return JSON.stringify({
      jsonrpc: '2.0', id: 0, result: { content: [{ type: 'text', text }], isError },
    }).replace('"id":0', '"id":18446744073709551615');
  }
  const payload = { tool: 'browser_continue', success: true, data, trace: { operationRef: 0 } };
  const before = response(payload);
  const advice = 'Check browser_reconnect using operation status and the task ID in recovery.arguments. '
    + 'Status reads retained task metadata. Resume browser work only after fresh evidence verifies the original browser process and target. '
    + 'Reconnect status cannot establish whether an earlier action completed. Before deciding what to do about that action, '
    + 'call browser_command with action task_operation, the original taskId and its requestId in params. '
    + 'Browser-wide pending counts cannot establish the outcome. Do not replay uncertain operations.';
  assert.equal(formatContinueReply(before), before.replace('native guidance', advice));
  for (const [variant, isError] of [
    [{ ...payload, data: { ...data, status: 'observed' } }],
    [{ ...payload, data: { ...data, status: 'retained_context' } }],
    [{ ...payload, data: { ...data, reason: 'retained_context_changed_during_observation' } }],
    [{ ...payload, tool: 'browser_open' }],
    [{ ...payload, success: false }],
    [payload, true],
  ]) {
    const line = response(variant, isError);
    assert.equal(formatContinueReply(line), line);
  }
  for (const line of ['{"jsonrpc":"2.0","id":1,"error":{"code":-32002}}', 'malformed reply']) {
    assert.equal(formatContinueReply(line), line);
  }
});
