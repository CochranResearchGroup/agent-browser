"""Retry a real click before and after its result expires, across an owner restart.

Run with the candidate CLI and its unit-test binary from the same checkout.
AB_RECEIPT_FIXTURE_TEST_BINARY supplies the latter. Only the clock supplied to
the service's cleanup transaction is synthetic. The page counts trusted clicks.
"""
import json
import os
import sqlite3
import subprocess
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from profile_duplicate_public import main


class ReceiptRetry:
    def __init__(self, original, replacement):
        self.receipt = None

    def respond(self, handler, envelope, selected):
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        clicks = []
        changed = threading.Condition()

        class Page(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.path != '/button':
                    self.send_error(404)
                    return
                page = b"""<!doctype html><title>Receipt click fixture</title>
                    <button id="submit">Submit fixture</button>
                    <script>let queue=Promise.resolve();
                      document.querySelector('button').onclick=e=>{
                        const trusted=e.isTrusted;
                        queue=queue.then(()=>fetch('/event',{method:'POST',body:String(trusted)}))
                      };window.fixtureDrain=()=>queue.then(()=>true);
                    </script>"""
                self.send_response(200)
                self.send_header('Content-Type', 'text/html')
                self.send_header('Content-Length', str(len(page)))
                self.end_headers()
                self.wfile.write(page)

            def do_POST(self):
                assert self.path == '/event'
                trusted = self.rfile.read(int(self.headers['Content-Length']))
                with changed:
                    clicks.append(trusted.decode())
                    changed.notify_all()
                self.send_response(204)
                self.end_headers()

        server = ThreadingHTTPServer(('127.0.0.1', 0), Page)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            request['url'] = f'http://127.0.0.1:{server.server_port}/button'
            task = call('browser_open', request)['taskId']
            selector = dict(taskId=task, selector='#submit')
            call('browser_command', dict(taskId=task, action='wait', params=dict(selector='#submit')))
            active_browsers = browsers()
            assert len(active_browsers) == 1, active_browsers
            browser_pid = active_browsers[0][0]
            private_executable = Path(os.readlink(f'/proc/{browser_pid}/exe'))
            assert private_executable.parent == root / 'chrome-build', private_executable
            identifier = call('browser_command', dict(taskId=task, action='task_operation',
                              params=dict(operation='new_request_id')))['requestId']

            def click(identifier=None):
                return call('browser_click', dict(selector, requestId=identifier) if identifier else selector)

            def observed(expected):
                with changed:
                    assert changed.wait_for(lambda: len(clicks) >= expected, timeout=10), clicks
                    assert clicks == ['true'] * expected, clicks
                return len(clicks)

            first = click(identifier)
            assert first['taskOperation']['requestId'] == identifier, first
            counts = [observed(1)]
            repeat = click(identifier)
            assert repeat['replayed'] is True, repeat
            counts.append(observed(1))
            db = root / '.agent-browser/service/runtime.sqlite3'
            marker = root / 'receipt-fixture-private-namespace'
            marker.write_text(os.readlink('/proc/self/ns/net'))

            def age_receipt():
                sweeper = Path(os.environ['AB_RECEIPT_FIXTURE_TEST_BINARY']).resolve(strict=True)
                fixture_test = 'native::browser_task_operation_retention::tests::private_chromium_receipt_fixture_advance_retry_window'
                result = subprocess.run([str(sweeper), fixture_test, '--exact', '--ignored', '--test-threads=1'],
                    env=dict(os.environ, AB_RECEIPT_FIXTURE_ROOT=str(root)),
                    capture_output=True, text=True, timeout=30)
                assert result.returncode == 0 and '1 passed' in result.stdout, (result.stdout, result.stderr)
                with sqlite3.connect(f'file:{db}?mode=ro', uri=True) as c:
                    state = json.loads(c.execute("SELECT json FROM state_documents WHERE kind='browser_session_state'").fetchone()[0])
                    assert identifier not in state.get('taskOperations', {}).get(task, {})
                    if c.execute("SELECT 1 FROM sqlite_schema WHERE name='task_operation_archive'").fetchone():
                        assert not c.execute('SELECT 1 FROM task_operation_archive WHERE task_id=? AND request_id=?',
                                             (task, identifier)).fetchone()
                    assert not c.execute('SELECT 1 FROM task_receipt_lifetimes WHERE task_id=? AND request_id=?',
                                         (task, identifier)).fetchone()

            previous_owner_pid = restart_owner(age_receipt)
            replay = rpc('tools/call', dict(name='browser_click', arguments=dict(selector, requestId=identifier)), allow_error=True)
            if 'content' in replay:
                replay = json.loads(replay['content'][0]['text'])
            failure = replay.get('data', {}).get('failure') or replay.get('failure')
            assert failure and failure['code'] == 'browser_task_operation_expired', replay
            assert failure['effectState'] == 'no_effect', failure
            counts.append(observed(1))
            fresh = click()
            assert fresh['taskOperation']['requestId'] != identifier, fresh
            counts.append(observed(2))
            # A read through the actual renderer drains the page's event queue
            # before checking the final count from the independent HTTP server.
            call('browser_command', dict(taskId=task, action='evaluate', params=dict(script='window.fixtureDrain()')))
            assert observed(2) == 2
            current_owner_pid = json.loads((root / 's/runtime-host.json').read_text())['pid']
            assert current_owner_pid != previous_owner_pid
            self.receipt = dict(passed=True, browser='private Chromium', tool='browser_click',
                                selector='#submit', trustedClickCounts=counts, ownerRestarted=True,
                                previousOwnerPid=previous_owner_pid, currentOwnerPid=current_owner_pid,
                                browserPid=browser_pid, withinWindowReplayed=True,
                                expiredRetry=failure['code'], replayEffect=failure['effectState'], freshRequestDistinct=True,
                                originalPayloadRemoved=True, permanentPerRequestMarker=False,
                                qualifiedClock='synthetic seven-day interval through production cleanup')
        finally:
            server.shutdown()
            server.server_close()


if __name__ == '__main__':
    main(scenario_factory=ReceiptRetry, worker_script=__file__)
