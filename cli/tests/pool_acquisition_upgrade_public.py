#!/usr/bin/env python3
"""Public browser_open regression for pending v1 SQLite acquisitions.

Run on Linux with an exact candidate binary and Chrome:
    python3 cli/tests/pool_acquisition_upgrade_public.py --binary BIN --chrome CHROME
The shared public workflow fixture supplies private namespaces, Chrome and X11.
"""

import copy
import hashlib
import json
import sqlite3
import threading
import time


ORIGINAL_KEY = 'synthetic-v1-pending-acquire'
APP = 'agent-browser'
POOL = 'main'


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


def mutation_kind(key):
    return 'remote_view_mutation:' + digest(f'{APP}:key:{key}')


def seed_legacy(db):
    # Frozen representations from the old writer. Do not serialize these through
    # the candidate code: this must keep testing already-persisted bytes.
    envelope = {'application': APP, 'request': {
        'operation': 'acquire', 'pool_name': POOL, 'idempotency_key': ORIGINAL_KEY}}
    documents = [
        ('remote_view_pool_request:' + digest('["agent-browser","main"]'),
         'agent-browser.remote-view-pool-request.v1',
         {'schemaVersion': 1, 'application': APP, 'pool': POOL, 'idempotencyKey': ORIGINAL_KEY}),
        (mutation_kind(ORIGINAL_KEY), 'agent-browser.remote-view-mutation.v1',
         {'schemaVersion': 1, 'envelope': envelope, 'outcome': None}),
    ]
    with sqlite3.connect(db) as connection:
        connection.executemany('INSERT INTO state_documents(kind,schema_version,json) VALUES(?,?,?)',
                               [(k, version, json.dumps(record)) for k, version, record in documents])


def legacy_bytes(db):
    # Compare the exact legacy head and mutation bytes across the lost reply.
    with sqlite3.connect(db) as connection:
        return connection.execute(
            "SELECT kind,schema_version,json FROM state_documents "
            "WHERE kind LIKE 'remote_view_pool_request:%' OR kind LIKE 'remote_view_mutation:%' "
            "ORDER BY kind").fetchall()


def outcomes(db):
    with sqlite3.connect(db) as connection:
        rows = connection.execute("SELECT json FROM state_documents WHERE kind LIKE 'remote_view_mutation:%'")
        records = [json.loads(row[0]) for row in rows]
    return {r['envelope']['request']['idempotency_key']: r['outcome'] for r in records
            if r['envelope']['request']['operation'] == 'acquire'}


class UpgradedPool:
    """Qualify legacy pool acquisition recovery with public MCP, SQLite and real Chrome."""

    exercise_background_maintenance = True

    def __init__(self, peer, fresh):
        self.peer = peer
        self.fresh = fresh
        self.phase = 'lost_reply'
        self.keys = []
        self.new_assignment = False
        self.maintenance_windows = threading.Event()
        self.receipt = None

    def respond(self, handler, envelope, selected):
        request = envelope['request']
        op = request['operation']
        occupied = self.phase in ('maintenance', 'healthy')
        status = 200
        if op == 'acquire':
            key = request['idempotency_key']
            self.keys.append(key)
            if self.phase == 'lost_reply':
                handler.close_connection = True
                return True
            if self.phase in ('refusal', 'maintenance'):
                status = 400
                value = {'schema_version': 1, 'code': 'desktop_provisioning_failed',
                         'message': 'Both synthetic reservations failed', 'retryable': False}
            else:
                self.new_assignment = True
                value = self.fresh['assignment']
        elif op == 'inventory':
            value = copy.deepcopy(self.peer['inventory'])
            entries = ([self.peer] if occupied else []) + ([self.fresh] if self.new_assignment else [])
            value['assignments'] = [entry['assignment'] for entry in entries]
            value['desktops'] = [entry['inventory']['desktops'][0] for entry in entries]
            value['pools'][0]['desktopMembers'] = [a['desktopId'] for a in value['assignments']]
        elif op == 'windows' and selected is self.peer and occupied:
            value = self.peer['windows']
            if self.phase == 'maintenance':
                self.maintenance_windows.set()
        else:
            return False
        body = json.dumps(value).encode()
        handler.send_response(status)
        handler.send_header('Content-Type', 'application/json')
        handler.send_header('Content-Length', str(len(body)))
        handler.end_headers()
        handler.wfile.write(body)
        return True

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        db = root / '.agent-browser/service/runtime.sqlite3'
        deadline = time.monotonic() + 20
        manifest = root / 's/runtime-host.json'
        while (not db.exists() or not manifest.exists()) and time.monotonic() < deadline:
            time.sleep(.05)
        assert db.is_file() and manifest.is_file(), 'private runtime missing before upgrade'
        restart_owner(lambda: seed_legacy(db))
        assert outcomes(db) == {ORIGINAL_KEY: None}
        legacy = legacy_bytes(db)

        def open_error():
            reply = rpc('tools/call', {'name': 'browser_open', 'arguments': request}, allow_error=True)
            if 'content' in reply:
                reply = json.loads(reply['content'][0]['text'])
            if 'failure' not in reply:
                reply = reply.get('data', reply)
            assert 'failure' in reply, reply
            return reply['failure']

        lost = open_error()
        assert lost['code'] == 'remote_view_pool_acquisition_readback_required', lost
        assert outcomes(db) == {ORIGINAL_KEY: None}
        assert self.keys == [ORIGINAL_KEY] and not browsers()

        assert legacy_bytes(db) == legacy, 'lost reply rewrote the old request'
        # A distinct runtime loads the unchanged old-format head. Its very
        # first open receives the definitive owner response for that request.
        restart_owner()
        self.phase = 'refusal'
        failure = open_error()
        assert failure['code'] == 'remote_view_pool_provisioning_failed', failure
        assert failure['providerCause'] == 'desktop_provisioning_failed', failure
        assert not failure.get('operationId'), failure
        action = failure['executableNextAction']
        assert action['executable'] and action['tool'] == 'remote_view_discovery', action
        journal = call('browser_command', {'action': 'failure_log',
                                           'params': {'occurrenceId': failure['occurrenceId']}})
        record, = journal['records']
        host_identity = json.loads(manifest.read_text())
        build = record['buildIdentity']
        assert build['binarySha256'] == host_identity['executableGeneration']
        assert record['occurrenceId'] == failure['occurrenceId']
        assert 'desktop_provisioning_failed' in record['summary'], record
        assert record['details']['recommendedAction'] == 'inspect_failed_remote_view_reservations', record
        assert record['details']['providerCause'] == failure['providerCause'], record
        journal_action = record['details']['executableNextAction']
        assert journal_action['executable'] and journal_action['tool'] == action['tool'], record
        assert action['arguments'] == journal_action['arguments'] == {'include_hidden': True}
        assert not record['references'].get('jobId') and not record['references'].get('sessionId'), record
        assert not record['details'].get('operationIdSha256'), record
        with sqlite3.connect(db) as connection:
            state = json.loads(connection.execute(
                "SELECT json FROM state_documents WHERE kind='browser_session_state'").fetchone()[0])
        assert not state['sessions'] and not state['browsers']
        assert not json.loads((db.parent / 'state.json').read_text()).get('jobs')
        assert outcomes(db) == {ORIGINAL_KEY: {'kind': 'acquire_provisioning_failed'}}
        assert self.keys == [ORIGINAL_KEY, ORIGINAL_KEY] and not browsers()

        # Supply an occupied active peer below the owner's maximum. The periodic
        # worker must actually inspect it before we can claim zero acquisitions.
        before_background = len(self.keys)
        self.phase = 'maintenance'
        assert self.maintenance_windows.wait(timeout=20), 'no background spare-capacity check'
        # The second observation proves that the first complete pass has returned.
        self.maintenance_windows.clear()
        assert self.maintenance_windows.wait(timeout=20), 'second maintenance pass missing'
        background_acquires = len(self.keys) - before_background
        assert background_acquires == 0 and not browsers()

        self.phase = 'healthy'
        result = call('browser_open', request)
        assert result['taskId'], result
        assert len(browsers()) == 1, browsers()
        assert len(self.keys) == 3 and self.keys[-1] != ORIGINAL_KEY, self.keys
        final = outcomes(db)
        assert final[self.keys[-1]]['kind'] == 'acquire' and all(final.values()), final
        self.receipt = {
            'passed': True,
            'legacyPendingKeyReplays': self.keys.count(ORIGINAL_KEY),
            'backgroundReplacementAcquisitions': background_acquires,
            'freshAcquisitions': len(self.keys) - self.keys.count(ORIGINAL_KEY),
            'launchedBrowserProcesses': len(browsers()),
            'readback': record['code'],
            'sourceRevision': build['sourceRevision'],
            'binarySha256': build['binarySha256'],
        }


if __name__ == '__main__':
    from profile_duplicate_public import main
    main(scenario_factory=UpgradedPool, worker_script=__file__)
