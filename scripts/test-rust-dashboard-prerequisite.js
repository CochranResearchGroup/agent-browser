import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';

const runner = new URL('./ci/rust-tests.sh', import.meta.url);
const currentSelection = new URL('../cli/src/workstation_install/current_selection.rs', import.meta.url);

function setup(t) {
  const root = mkdtempSync(join(tmpdir(), 'agent-browser-rust-dashboard-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const scripts = join(root, 'scripts', 'ci');
  const dashboard = join(root, 'packages', 'dashboard', 'out');
  const calls = join(root, 'cargo-calls');
  const bin = join(root, 'bin');
  mkdirSync(scripts, { recursive: true });
  mkdirSync(bin);
  copyFileSync(runner, join(scripts, 'rust-tests.sh'));
  writeFileSync(join(bin, 'uname'), '#!/bin/sh\necho Linux\n', { mode: 0o755 });
  writeFileSync(join(scripts, 'cargo-safe.sh'), [
    '#!/usr/bin/env bash',
    'printf "%s\\n" "$*" >> "$CARGO_CALL_LOG"',
    'if [[ "$CARGO_FIXTURE_STATUS" != 0 ]]; then',
    '  echo "assertion failed: selected generation ready" >&2',
    'fi',
    'exit "$CARGO_FIXTURE_STATUS"',
    '',
  ].join('\n'), { mode: 0o755 });

  return {
    writeAsset: (relativePath, content) => {
      const path = join(dashboard, relativePath);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, content);
    },
    calls: () => existsSync(calls) ? readFileSync(calls, 'utf8').trim().split('\n') : [],
    run: (args, cargoStatus = 0) => spawnSync('bash', [join(scripts, 'rust-tests.sh'), ...args], {
      cwd: root,
      env: {
        ...process.env,
        PATH: bin + ':' + process.env.PATH,
        CARGO_CALL_LOG: calls,
        CARGO_FIXTURE_STATUS: String(cargoStatus),
        RUST_TEST_STACK_SIZE_BYTES: '16777216',
      },
      encoding: 'utf8',
    }),
  };
}

test('missing dashboard returns a setup result before a matching focused test can start', (t) => {
  const fixture = setup(t);
  const result = fixture.run(['--focused', 'accepted_upgrade_recovery_allows_absent_presentation']);
  assert.equal(result.status, 78, result.stderr);
  assert.match(result.stderr, /dashboard_test_setup_required/);
  assert.match(result.stderr, /pnpm build:dashboard/);
  assert.deepEqual(fixture.calls(), []);
});

test('focused dashboard preflight matches the current Rust test declarations', () => {
  const assetIndependentTest = 'accepted_upgrade_recovery_survives_resume_stop_reason_replacement';
  const tests = [...readFileSync(currentSelection, 'utf8').matchAll(
    /^\s*#\[test\]\s*(?:#\[[^\n]+\]\s*)*fn ([a-z0-9_]+)\(/gm,
  )].map(match => match[1]);
  assert.ok(tests.includes(assetIndependentTest), 'confirm the asset-independent exemption still exists');
  const dashboardTests = tests.filter(name => name !== assetIndependentTest);
  assert.ok(dashboardTests.length > 0);

  const loop = /for test_name in \\\n([\s\S]+?); do/.exec(readFileSync(runner, 'utf8'));
  assert.ok(loop, 'find the focused dashboard preflight test list');
  const focusedTests = loop[1].split('\\\n').map(name => name.trim());
  assert.deepEqual(focusedTests.sort(), dashboardTests.sort());
});

test('placeholder and incomplete exports block installation test selections', (t) => {
  const fixture = setup(t);
  const selections = [
    ['--focused', 'current_selection::tests'],
    ['--focused', 'recovery_rejects_dashboard_claiming_another_executable'],
    ['--compartment', 'cli-workstation'],
    [],
  ];
  fixture.writeAsset('index.html', '<!DOCTYPE html><p>Dashboard not built. Run pnpm build</p>');
  fixture.writeAsset('_next/static/chunks/stale.js', 'window.stale = true;');
  for (const args of selections) {
    const result = fixture.run(args);
    assert.equal(result.status, 78, args.join(' '));
    assert.match(result.stderr, /dashboard_test_setup_required/);
  }
  fixture.writeAsset('index.html', '');
  assert.equal(fixture.run(selections[0]).status, 78);
  assert.deepEqual(fixture.calls(), []);

  const indexOnly = setup(t);
  indexOnly.writeAsset('index.html', '<!DOCTYPE html><p>Agent Browser</p>');
  indexOnly.writeAsset('elsewhere.js', 'window.ready = true;');
  const result = indexOnly.run(selections[0]);
  assert.equal(result.status, 78);
  indexOnly.writeAsset('_next/static/chunks/empty.js', '');
  assert.equal(indexOnly.run(selections[0]).status, 78);
  assert.deepEqual(indexOnly.calls(), []);
});

test('built dashboard permits tests and preserves the Cargo failure', (t) => {
  const fixture = setup(t);
  fixture.writeAsset('index.html', '<!DOCTYPE html><script src="/_next/static/chunks/app.js"></script>');
  fixture.writeAsset('_next/static/chunks/app.js', 'window.ready = true;');
  const focused = 'workstation_install::current_selection::tests::recovery_observes_selected_dashboard_assets_not_controller_assets';
  const success = fixture.run(['--focused', focused]);
  assert.equal(success.status, 0, success.stderr);
  const failure = fixture.run(['--compartment', 'cli-workstation'], 101);
  assert.equal(failure.status, 101, failure.stderr);
  assert.match(failure.stderr, /assertion failed: selected generation ready/);
  assert.doesNotMatch(failure.stderr, /dashboard_test_setup_required/);
  assert.equal(fixture.calls().length, 2);
  assert.ok(fixture.calls()[0].includes(focused));
});

test('unrelated focused tests and compartments run without dashboard assets', (t) => {
  const fixture = setup(t);
  for (const args of [
    ['--focused', 'accepted_upgrade_recovery_survives_resume_stop_reason_replacement'],
    ['--focused', 'install_doctor_dashboard_runtime_manifest_shape_stays_public_safe'],
    ['--compartment', 'candidate'],
  ]) {
    const result = fixture.run(args);
    assert.equal(result.status, 0, result.stderr);
  }
  assert.equal(fixture.calls().length, 3);
});
