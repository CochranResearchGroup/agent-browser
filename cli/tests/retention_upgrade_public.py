"""Upgrade a populated schema-7 fixture and exercise its existing Chromium task.

Uses a synthetic qualified clock and an isolated SQLite store, real public
handoff/operation commands, an actual owner restart, and trusted X11 input.

To reproduce diagnostic cleanup committing before the legacy receipt expires:
    AB_FIXTURE_TRACE_RECEIPT_COMMIT=1 python3 cli/tests/retention_upgrade_public.py --binary PATH --chrome PATH
"""
import copy
import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import closing
from pathlib import Path
from urllib.parse import urljoin

from diagnostic_retention_public import wait_for
from disposable_handoff_expiry_public import CREATED, DisposableExpiry
from profile_duplicate_public import main

DAY = 86_400_000
LEGACY_CLICK = 'upgrade-legacy-click'
FINITE = 'human-aaaabbbb-0000-4000-8000-000000000858'


class PopulatedUpgrade(DisposableExpiry):
    def __init__(self, original, replacement):
        super().__init__(original, replacement)
        self.clicks = []
        self.changed = threading.Condition()

    def serve_page(self, handler):
        if handler.path == '/upgrade-event?trusted=true':
            with self.changed:
                self.clicks.append(True)
                self.changed.notify_all()
            handler.send_response(204)
            handler.end_headers()
            return True
        if handler.path != '/upgrade-click':
            return False
        page = b"""<!doctype html><title>Upgrade click receiver</title>
          <button id="submit" style="position:fixed;inset:0">Submit</button>
          <script>let queue=Promise.resolve();submit.onclick=e=>{
            const trusted=e.isTrusted;
            queue=queue.then(()=>fetch('/upgrade-event?trusted='+trusted));
          };window.fixtureDrain=()=>queue.then(()=>true)</script>"""
        handler.send_response(200)
        handler.send_header('Content-Type', 'text/html')
        handler.send_header('Content-Length', str(len(page)))
        handler.end_headers()
        handler.wfile.write(page)
        return True

    def received(self, count):
        with self.changed:
            assert self.changed.wait_for(lambda: len(self.clicks) >= count, 6), self.clicks
            assert len(self.clicks) == count, self.clicks

    @staticmethod
    def physical_click(root, pid):
        items = Path('/proc', str(pid), 'environ').read_bytes().split(b'\0')
        display = next(item[8:].decode() for item in items if item.startswith(b'DISPLAY='))
        env = dict(os.environ, DISPLAY=display, XAUTHORITY=str(root / 'Xauthority'))

        def xdo(*args):
            return subprocess.check_output(['xdotool', *args], env=env, timeout=5, text=True).strip()

        window = xdo('search', '--onlyvisible', '--pid', str(pid)).splitlines()[0]
        xdo('windowactivate', '--sync', window)
        bounds = dict(line.split('=', 1) for line in xdo('getwindowgeometry', '--shell', window).splitlines())
        xdo('mousemove', '--window', window, str(int(bounds['WIDTH']) // 2),
            str(int(bounds['HEIGHT']) // 2), 'click', '1')

    def exercise(self, root, request, rpc, call, restart_owner, browsers, _requests):
        db_path = root / '.agent-browser/service/runtime.sqlite3'
        request['url'] = urljoin(request['url'], '/upgrade-click')
        task = call('browser_open', request)['taskId']
        bookmark = call('browser_handoff', dict(taskId=task, interaction='interactive'))['handoffId']
        selector = dict(taskId=task, selector='#submit', requestId=LEGACY_CLICK)
        call('browser_click', selector)
        self.received(1)
        (browser_pid, _), = browsers()

        # Only the pre-upgrade data layout is synthesized. The legacy click's
        # fingerprint, process identity, target and observed effect are genuine.
        def populate():
            with sqlite3.connect(db_path) as db:
                state = json.loads(db.execute(
                    "SELECT json FROM state_documents WHERE kind='browser_session_state'").fetchone()[0])
                assert LEGACY_CLICK in state['taskOperations'][task]
                for (table,) in db.execute(
                        "SELECT name FROM sqlite_schema WHERE type='table' AND name GLOB 'task_receipt_*'").fetchall():
                    db.execute('DROP TABLE "' + table + '"')
                assert not db.execute(
                    "SELECT 1 FROM runtime_metadata WHERE key='diagnostic_retention_origin_ms'").fetchone()
                links = state['remoteViewTabHandoffs']
                assert not links[bookmark].get('expiresAtMs')
                links[FINITE] = dict(copy.deepcopy(links[bookmark]), id=FINITE,
                                     expiresAtMs=CREATED + 50 * DAY)
                links[FINITE].pop('retentionTime', None)
                for i in range(2800):
                    state['navigationHistory'].append(dict(profileId='ended', sessionId='ended',
                        browserId='ended', tabId=f'ended-{i}', targetId='ended',
                        url=f'https://fixture.invalid/dated-{i}', visitedAtMs=CREATED - 40 * DAY))
                for label, stamp in [('undated', 0), ('new', CREATED)]:
                    state['navigationHistory'].append(dict(profileId='ended', sessionId='ended',
                        browserId='ended', tabId=label, targetId='ended',
                        url=f'https://fixture.invalid/{label}', visitedAtMs=stamp))
                db.execute("UPDATE state_documents SET json=? WHERE kind='browser_session_state'",
                           [json.dumps(state, separators=(',', ':'))])
                db.execute("""CREATE TABLE IF NOT EXISTS terminal_history_archive(
                    sequence INTEGER PRIMARY KEY,kind TEXT NOT NULL,digest TEXT NOT NULL,json TEXT NOT NULL,
                    UNIQUE(kind,digest))""")
                for i in range(298):
                    label, stamp = f'session-{i}', CREATED - 40 * DAY if i else 0
                    db.execute('INSERT INTO terminal_history_archive(kind,digest,json) VALUES(?,?,?)',
                        ('sessionHistory', label, json.dumps(dict(id=label, name=label, profileId='ended', browserId='ended',
                            createdAtMs=stamp, lastActivityAtMs=stamp, endedAtMs=stamp, reason='heartbeat_expired'))))
                db.execute('PRAGMA user_version=7')

        def snapshot():
            with sqlite3.connect(db_path) as db:
                metadata = dict(db.execute("SELECT key,value FROM runtime_metadata WHERE key GLOB 'diagnostic_retention_*'"))
                state = json.loads(db.execute(
                    "SELECT json FROM state_documents WHERE kind='browser_session_state'").fetchone()[0])
                nav = [row['url'] for row in state['navigationHistory'] if row['url'].startswith('https://fixture.invalid/')]
                archive, undated_archive = db.execute(
                    "SELECT COUNT(*),COUNT(*) FILTER (WHERE digest='session-0') "
                    "FROM terminal_history_archive WHERE digest LIKE 'session-%'").fetchone()
                return dict(origin=metadata.get('diagnostic_retention_origin_ms'), nav=nav, archive=archive,
                            undatedArchive=undated_archive,
                            archiveCursor=json.loads(metadata.get('diagnostic_retention_archive_backfill', 'null')),
                            schema=db.execute('PRAGMA user_version').fetchone()[0],
                            error=metadata.get('diagnostic_retention_error'),
                            batch=json.loads(metadata.get('diagnostic_retention_last_batch', '{}')))

        def wait_for_cleanup(read, seconds, failure):
            def timeout_message():
                row = snapshot()
                batch = row['batch']
                manifest = root / 's/runtime-host.json'
                owner_alive = False
                if manifest.exists():
                    pid = json.loads(manifest.read_text())['pid']
                    owner_alive = Path('/proc', str(pid)).exists()
                progress = dict(fixtureTimeMs=int(self.clock.read_text()), ownerAlive=owner_alive,
                                schema=row['schema'], originMs=row['origin'], archiveCursor=row['archiveCursor'],
                                evaluatedAtMs=batch.get('evaluatedAtMs'), moreEligible=batch.get('moreEligible'),
                                seededNavigation=len(row['nav']), seededArchive=row['archive'], error=row['error'])
                return f'{failure}. Last observed retention state {json.dumps(progress, sort_keys=True)}'
            return wait_for(read, seconds, timeout_message)

        def handoff(link, operation='inspect', **options):
            return call('dashboard_service_request', dict(action='service_remote_view_handoff_resolve',
                serviceName='fixture', agentName='fixture', taskName='Open retained bookmark',
                params=dict(handoffId=link, handoffOperation=operation, nativeDesktop=True, **options)))

        def read_batch(moment, *, drained=False):
            # Ten polls per second must not decode thousands of historical rows.
            with closing(sqlite3.connect(db_path)) as db:
                metadata = dict(db.execute(
                    "SELECT key,value FROM runtime_metadata WHERE key IN "
                    "('diagnostic_retention_error','diagnostic_retention_last_batch')"))
            error = metadata.get('diagnostic_retention_error')
            assert not error, error
            batch = json.loads(metadata.get('diagnostic_retention_last_batch', '{}'))
            if batch.get('evaluatedAtMs') != moment or (drained and batch['moreEligible']):
                return None
            return snapshot()

        def receipt_imported():
            with closing(sqlite3.connect(db_path)) as db:
                return db.execute('PRAGMA user_version').fetchone()[0] == 9

        first_owner = restart_owner(populate)
        call('dashboard_ready', {})
        assert handoff(bookmark)['status'] == 'active'
        assert handoff(bookmark, 'open')['operatorVisible']['state'] == 'ready'
        old = handoff(FINITE)
        assert old['status'] == 'time_unqualified' and 'legacy_time_unqualified' in old['timeError'], old
        repaired = handoff(FINITE, 'set_link_lifetime', ttlMs=50 * DAY)
        assert repaired['handoffId'] == FINITE and repaired['expiresAtMs'] == CREATED + 50 * DAY
        assert snapshot()['schema'] == 8
        replay = call('browser_click', selector)
        assert replay['replayed'] and len(self.clicks) == 1

        binary = sys.argv[sys.argv.index('--binary') + 1]
        env = dict(os.environ, HOME=str(root), AGENT_BROWSER_HOME=str(root / '.agent-browser'))
        def retention(*args):
            out = subprocess.run([binary, 'runtime', 'history', 'retention', *args, '--json'],
                                 env=env, check=True, timeout=15, text=True, capture_output=True)
            return json.loads(out.stdout)['data']
        retention('set', '{"maximumBytes":4096}')
        first = wait_for_cleanup(lambda: read_batch(CREATED), 105, 'first automatic upgrade cleanup timed out')
        assert first['origin'] == str(CREATED)
        # Receipt import commits independently from diagnostic removal.
        wait_for_cleanup(receipt_imported, 8, 'first populated receipt import did not guard schema 9')
        assert first['batch']['moreEligible'] and first['batch']['removedByAge']['records'] == 128
        assert 'https://fixture.invalid/undated' in first['nav'] and first['undatedArchive'] == 1
        self.physical_click(root, browser_pid)
        self.received(2)
        before_restart = len(snapshot()['nav'])
        assert 0 < before_restart < 2802

        # Interrupt between committed batches. The restarted owner must reuse
        # the original grace origin, process, task, URL and archived cursor.
        sixth_day = CREATED + 6 * DAY
        second_owner = restart_owner(lambda: self.clock.write_text(str(sixth_day)))
        assert first_owner != second_owner
        assert handoff(bookmark)['expired'] is False
        assert handoff(FINITE)['expiresAtMs'] == repaired['expiresAtMs']
        assert handoff(FINITE, 'open')['operatorVisible']['state'] == 'ready'
        assert call('browser_click', selector)['replayed']
        self.received(2)
        resumed = wait_for_cleanup(lambda: read_batch(sixth_day), 105, 'restarted owner did not resume migration')
        assert resumed['origin'] == str(CREATED) and resumed['schema'] == 9
        assert 'https://fixture.invalid/undated' in resumed['nav'] and resumed['undatedArchive'] == 1
        assert len(resumed['nav']) <= before_restart
        self.physical_click(root, browser_pid)
        self.received(3)

        receipt_trace = []
        started = time.monotonic()

        def receipt_progress():
            # The diagnostic and receipt values share one SQLite read snapshot. The exact
            # request key distinguishes this marker from other expired requests.
            with closing(sqlite3.connect(db_path)) as db:
                diagnostic, lower, ended, upper, window, expired, markers = db.execute("""
                    SELECT (SELECT value FROM runtime_metadata WHERE key='diagnostic_retention_last_batch'),
                           c.observed_lower_ms,l.ended,e.closed_upper_ms,l.window_ms,l.expired,n.legacy_markers
                    FROM task_receipt_clock c JOIN task_receipt_counts n ON n.id=c.id
                    LEFT JOIN task_receipt_lifetimes l ON l.task_id=? AND l.request_id=?
                    LEFT JOIN task_receipt_epochs e ON e.generation=l.ended
                    WHERE c.id=1""", (task, LEGACY_CLICK)).fetchone()
            batch = json.loads(diagnostic)
            state = dict(diagnosticMs=batch['evaluatedAtMs'], moreEligible=batch['moreEligible'],
                         receiptMs=lower, endedGeneration=ended, epochClosedMs=upper, windowMs=window,
                         expired=expired, legacyMarkers=markers)
            if not receipt_trace or receipt_trace[-1]['state'] != state:
                entry = dict(elapsedMs=round((time.monotonic() - started) * 1000), state=state)
                receipt_trace.append(entry)
                if len(receipt_trace) > 16:
                    del receipt_trace[1]
                print(json.dumps(dict(receiptObservation=entry)), flush=True)
            return state

        trace_commit = os.environ.get('AB_FIXTURE_TRACE_RECEIPT_COMMIT') == '1'
        last_day = CREATED + 31 * DAY
        if trace_commit:
            # Let day-six cleanup finish while the original is still replayable.
            # The next diagnostic batch can finish before the receipt sweep begins.
            wait_for_cleanup(lambda: read_batch(sixth_day, drained=True), 135,
                             'day-six diagnostic backlog did not drain')

            def original_window_observed():
                state = receipt_progress()
                return (state['receiptMs'] == sixth_day and state['expired'] == 0
                        and state['epochClosedMs'] is not None and state['windowMs'] == 7 * DAY
                        and state['epochClosedMs'] + state['windowMs'] <= last_day)
            wait_for(original_window_observed, 135, lambda: f'Original retry window was not observed: {receipt_trace}')
            # Capture only the first committed "drained" publication for this
            # fixture. If the transaction rolls back, its observation does too.
            # External polling alone cannot reliably witness the gap between commits.
            with closing(sqlite3.connect(db_path)) as db, db:
                db.execute("""CREATE TABLE fixture_drain_observation(
                    task TEXT, request TEXT, moment INTEGER, marker INTEGER, markers INTEGER, receipt_ms INTEGER)""")
                db.execute('INSERT INTO fixture_drain_observation(task,request,moment) VALUES(?,?,?)',
                           (task, LEGACY_CLICK, last_day))
                db.execute("""CREATE TRIGGER fixture_on_diagnostic_drain AFTER UPDATE OF value ON runtime_metadata
                    WHEN NEW.key='diagnostic_retention_last_batch' BEGIN
                    UPDATE fixture_drain_observation SET marker=(
                        SELECT l.expired FROM task_receipt_lifetimes l WHERE l.task_id=task AND l.request_id=request),
                        markers=(SELECT legacy_markers FROM task_receipt_counts WHERE id=1),
                        receipt_ms=(SELECT observed_lower_ms FROM task_receipt_clock WHERE id=1)
                    WHERE receipt_ms IS NULL AND moment=json_extract(NEW.value,'$.evaluatedAtMs')
                      AND json_extract(NEW.value,'$.moreEligible')=0;
                    END""")
        receipt_progress()
        self.clock.write_text(str(last_day))
        def drained():
            row = read_batch(last_day, drained=True)
            return row if row and not row['batch']['moreEligible'] and not row['nav'] and row['archive'] == 0 else None
        final = wait_for_cleanup(drained, 135, 'late pass did not finish grace and drain eligible rows')
        at_drain = None
        if trace_commit:
            with closing(sqlite3.connect(db_path)) as db:
                marker, markers, receipt_ms = db.execute('SELECT marker,markers,receipt_ms FROM fixture_drain_observation').fetchone()
            at_drain = dict(diagnosticMs=last_day, receiptMs=receipt_ms, exactExpired=marker, legacyMarkers=markers)
            print(json.dumps(dict(diagnosticDrain=at_drain)), flush=True)
            assert marker == 0 and markers == 0 and receipt_ms == sixth_day, at_drain

        def original_expired():
            state = receipt_progress()
            return state['expired'] == 1 and state['legacyMarkers'] >= 1
        wait_for(original_expired, 135, lambda: f'Legacy request marker did not commit: {receipt_trace}')
        report = retention()
        assert final['origin'] == str(CREATED) and report['lastError'] is None
        assert report['lastBatch']['remaining']['logicalBytes'] <= 4096, report['lastBatch']
        assert report['operationReceipts']['legacyReplayMarkers'] >= 1
        rejected = rpc('tools/call', dict(name='browser_click', arguments=selector), allow_error=True)
        if 'content' in rejected:
            rejected = json.loads(rejected['content'][0]['text'])
        failure = rejected.get('data', {}).get('failure') or rejected.get('failure')
        assert failure and failure['code'] == 'browser_task_operation_expired', rejected
        assert failure['effectState'] == 'no_effect', failure

        def drain_clicks(expected):
            call('browser_command', dict(taskId=task, action='evaluate', params=dict(script='window.fixtureDrain()')))
            self.received(expected)
            return len(self.clicks)

        after_retry = drain_clicks(3)
        assert handoff(bookmark, 'open')['operatorVisible']['state'] == 'ready'
        assert handoff(FINITE)['status'] == 'active'
        fresh = call('browser_click', dict(taskId=task, selector='#submit'))
        assert fresh['taskOperation']['requestId'] != LEGACY_CLICK
        after_fresh = drain_clicks(4)
        print(json.dumps(dict(legacyRetry=failure['code'], replayEffect=failure['effectState'],
                              clickCountAfterRetry=after_retry, clickCountAfterFresh=after_fresh)), flush=True)
        assert browsers()[0][0] == browser_pid
        republished = snapshot()
        assert not republished['nav'] and republished['archive'] == 0
        assert republished['schema'] == 9 and republished['origin'] == str(CREATED)
        call('browser_close', dict(taskId=task))
        wait_for(lambda: not browsers(), 15, 'fixture browser did not close')
        self.receipt = dict(passed=True, inputCounts=[1,1,2,2,3,3,4], schemaProgression=[7,8,9],
            bookmarkContinuity=True, originalBrowserPreserved=True, ownerRestarts=2,
            oldFiniteRenewedAtSameId=True, graceOriginMs=int(final['origin']),
            originalNavigationRecords=2802, originalArchiveRecords=298,
            finalSeededNavigation=len(final['nav']), finalSeededArchive=final['archive'],
            firstAgeRemovals=first['batch']['removedByAge'], remaining=report['lastBatch']['remaining'],
            receiptObservations=receipt_trace,
            expiredRetry=failure['code'], replayEffect=failure['effectState'],
            legacyReplayMarkers=report['operationReceipts']['legacyReplayMarkers'])
        if trace_commit:
            self.receipt['diagnosticDrain'] = at_drain


if __name__ == '__main__':
    main(PopulatedUpgrade, __file__)
