"""Exercise autonomous cleanup and physical input on a private Chromium/X11 runtime."""
import datetime
import json
import os
from pathlib import Path
import shlex
import sqlite3
import subprocess
import sys
import tempfile
import time

from profile_duplicate_public import main


def fixture_clock():
    """The private runtime consumes the same finite service contract as production."""
    for line in sys.stdin:
        request = json.loads(line)
        if request.get('id') == 2:
            instant = datetime.datetime.now(datetime.timezone.utc).isoformat()
            observation = {
                'contract_version': '2.0', 'epoch': '10000000-0000-4000-8000-000000000001',
                'status': 'qualified_live', 'bound': 'finite', 'authentication': 'NTS-verified',
                'measurement': {'counter': str(time.monotonic_ns()), 'frequency_hz': '1000000000'},
                'estimate': {'earliest_utc': instant, 'latest_utc': instant},
            }
            print(json.dumps({'jsonrpc': '2.0', 'id': 2, 'result': {
                'content': [{'type': 'text', 'text': json.dumps(observation)}]}}), flush=True)


def wait_for(read, seconds, failure):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = read()
        if result:
            return result
        time.sleep(.1)
    raise AssertionError(failure() if callable(failure) else failure)


class DiagnosticRetention:
    def __init__(self, original, replacement):
        self.receipt = None

    def respond(self, handler, envelope, selected):
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        binary = sys.argv[sys.argv.index('--binary') + 1]
        env = dict(PATH=os.environ['PATH'], HOME=str(root), AGENT_BROWSER_HOME=str(root / '.agent-browser'),
                   AGENT_BROWSER_SOCKET_DIR=str(root / 's'))
        for key in ('XDG_RUNTIME_DIR', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_CACHE_HOME'):
            env[key] = str(root / key.lower())
        database = root / '.agent-browser/service/runtime.sqlite3'

        def retention(*arguments):
            result = subprocess.run([binary, 'runtime', 'history', 'retention', *arguments, '--json'],
                                    env=env, capture_output=True, text=True, timeout=15, check=True)
            payload = json.loads(result.stdout)
            assert payload['success'], payload
            return payload['data']

        def batch():
            with sqlite3.connect(database) as db:
                row = db.execute("SELECT value FROM runtime_metadata WHERE key='diagnostic_retention_last_batch'").fetchone()
            return json.loads(row[0]) if row else {}

        task = call('browser_open', request)
        visible = call('browser_handoff', dict(taskId=task['taskId']))
        assert visible['operatorVisible']['state'] == 'ready'
        policy = retention('set', '{"maximumBytes":2048}')['policy']
        assert policy == {'navigationDays': 7, 'summaryDays': 30, 'maximumBytes': 2048}

        now_ms = int(time.time() * 1000)
        # Seed only synthetic history in the namespace-owned store. Keep the
        # current browser/tab/profile and every live operation as originally issued.
        with sqlite3.connect(database) as db:
            db.execute('BEGIN IMMEDIATE')
            state = json.loads(db.execute("SELECT json FROM state_documents WHERE kind='browser_session_state'").fetchone()[0])
            for i in range(1024):
                state['navigationHistory'].append(dict(profileId='ended', sessionId='ended', browserId='ended',
                    tabId=f'ended-{i}', targetId='synthetic', url=f'https://example.invalid/navigation/{i}',
                    visitedAtMs=now_ms - 2000 + i))
            db.execute("UPDATE state_documents SET json=? WHERE kind='browser_session_state'", (json.dumps(state),))

        first = wait_for(lambda: (r if (r := batch()).get('moreEligible') else None),
                         105, 'runtime owner did not automatically start cleanup')
        assert first['removedForBudget']['records'] == 128, first

        # Deliver ordinary physical keyboard input through X11 while the owner
        # reports additional cleanup work. This path does not use Agent Browser
        # input permission or any provider credential.
        pid, = [pid for pid, _ in browsers()]
        for sock in sorted((root / 'x11-sockets').glob('X*')):
            xenv = dict(env, DISPLAY=':' + sock.name[1:], XAUTHORITY=str(root / 'Xauthority'))
            find = subprocess.run(['xdotool', 'search', '--onlyvisible', '--pid', str(pid)],
                                  env=xenv, capture_output=True, text=True, timeout=3)
            if find.returncode == 0 and find.stdout.strip():
                break
        else:
            raise AssertionError('fixture browser has no visible X11 window')
        subprocess.run(['xdotool', 'windowactivate', '--sync', find.stdout.splitlines()[0]], env=xenv, check=True, timeout=3)
        for keys in [['key', '--clearmodifiers', 'ctrl+l'], ['type', '--clearmodifiers', '--delay', '0',
                      request['url'].rsplit('/', 1)[0] + '/check-source'], ['key', '--clearmodifiers', 'Return']]:
            subprocess.run(['xdotool', *keys], env=xenv, check=True, timeout=3)
        wait_for(lambda: any(r['path'] == '/check-source' for r in get_requests), 8,
                 'physical input failed to navigate while cleanup was active')
        wait_for(lambda: (r if not (r := batch()).get('moreEligible', True) else None),
                 60, 'background batches failed to drain eligible history')
        result = retention()
        assert result['lastError'] is None, result['lastError']
        assert result['lastBatch']['remaining']['logicalBytes'] <= policy['maximumBytes']
        assert result['lastBatch']['overBudgetBytes'] == 0
        assert result['physicalDatabaseBytes'] >= result['mainDatabaseBytes'] > 0
        assert [pid for pid, _ in browsers()] == [pid]
        self.receipt = dict(passed=True, physicalInputReceived=True, originalBrowserPreserved=True,
                            firstBatchRemoved=first['removedForBudget'],
                            remaining=result['lastBatch']['remaining'], configuredPolicy=policy)


if __name__ == '__main__':
    if '--fixture-clock' in sys.argv:
        fixture_clock()
    else:
        with tempfile.TemporaryDirectory(prefix='ab-retention-clock-') as directory:
            helper = Path(directory) / 'stable-time'
            helper.write_text('#!/bin/sh\nexec ' + shlex.quote(sys.executable) + ' ' +
                              shlex.quote(str(Path(__file__).resolve())) + ' --fixture-clock\n')
            helper.chmod(0o700)
            os.environ['PATH'] = directory + os.pathsep + os.environ['PATH']
            main(scenario_factory=DiagnosticRetention, worker_script=__file__)
