"""Reuse a known native desktop while unrelated owner state advances."""
import json
import sqlite3
import time

from profile_duplicate_public import main


class KnownDesktop:
    def __init__(self, original, replacement):
        self.operations = []
        self.receipt = None
        self.peer_db = None
        self.sequence = None
        self.changed_link = None

    def respond(self, handler, envelope, selected):
        operation = envelope['request']['operation']
        self.operations.append(operation)
        if self.peer_db and operation == 'observe_native_handoff_use':
            with sqlite3.connect(self.peer_db) as db:
                state = json.loads(db.execute(
                    "select json from state_documents where kind='browser_session_state'"
                ).fetchone()[0])
                if self.changed_link:
                    state['remoteViewTabHandoffs'][self.changed_link]['targetExpired'] = True
                else:
                    state['nextSessionSequence'] += 1
                    self.sequence = state['nextSessionSequence']
                db.execute("update state_documents set json=? where kind='browser_session_state'",
                           (json.dumps(state),))
            self.peer_db = None
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        task = call('browser_open', request)
        focus = dict(taskId=task['taskId'])
        first = call('browser_handoff', focus)
        self.operations.clear()
        db_path = root / '.agent-browser/service/runtime.sqlite3'
        self.peer_db = db_path
        start = time.monotonic()
        again = call('browser_handoff', focus)
        elapsed = round((time.monotonic() - start) * 1000)
        assert first['handoffId'] == again['handoffId'] and again['operatorVisible']['state'] == 'ready'
        assert 'inventory' not in self.operations, (elapsed, self.operations)
        with sqlite3.connect(db_path) as db:
            state = json.loads(db.execute(
                "select json from state_documents where kind='browser_session_state'"
            ).fetchone()[0])
        assert self.sequence == state['nextSessionSequence']
        operations = list(self.operations)
        self.changed_link = first['handoffId']
        self.peer_db = db_path
        rejected = rpc('tools/call', dict(name='browser_handoff', arguments=focus), allow_error=True)
        assert rejected['data']['failure']['code'] == 'remote_view_human_use_target_changed', rejected
        self.receipt = dict(knownDesktopFocusMs=elapsed, operations=operations, changedLinkRejected=True)


if __name__ == '__main__':
    main(scenario_factory=KnownDesktop, worker_script=__file__)
