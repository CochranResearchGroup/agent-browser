#!/usr/bin/env python3
"""A CDP-free conversion of a retained task must continue on its current desktop.

Run with python3 cli/tests/retained_mode_conversion_public.py --binary BIN --chrome CHROME.
"""

import json
import time

from pool_acquisition_upgrade_public import outcomes


class RetainedModeConversion:
    """Recover an unavailable retained assignment through the original mode operation."""

    def __init__(self, original, _spare):
        self.original = original
        self.browsers = None
        self.acquisitions = []
        self.launch_assignments = []
        self.reject_placement = False
        self.receipt = None

    def respond(self, handler, envelope, _selected):
        request = envelope['request']
        if request['operation'] == 'launch_environment':
            self.launch_assignments.append(request['assignment_id'])
        if (request['operation'] == 'observe_assignment' and self.reject_placement
                and self.browsers and not self.browsers()):
            handler.send_error(503, 'Retained assignment temporarily unavailable')
            return True
        if request['operation'] == 'acquire':
            self.acquisitions.append(request['idempotency_key'])
            handler.close_connection = True
            return True
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        deadline = time.monotonic() + 20
        while not (root / 's/runtime-host.json').is_file() and time.monotonic() < deadline:
            time.sleep(.05)
        task = call('browser_open', request)
        task_id = task['taskId']
        visible = call('browser_handoff', {'taskId': task_id})
        assert visible['operatorVisible']['state'] == 'ready', visible
        # An independent open tries to grow the already occupied pool. Lose
        # that response and keep the resulting original acquisition key pending.
        independent = dict(request, profileMode='disposable', taskKey='independent')
        independent.pop('profile')
        failed = rpc('tools/call', {'name':'browser_open','arguments':independent}, allow_error=True)
        failure = failed.get('data', failed).get('failure', {})
        assert failure.get('code') == 'remote_view_pool_acquisition_readback_required', str(failed)[:300]
        assert len(self.acquisitions) == 1, self.acquisitions
        prior = list(self.acquisitions)
        db = root / '.agent-browser/service/runtime.sqlite3'
        before = outcomes(db)
        assert prior[0] in before and before[prior[0]] is None
        self.browsers = browsers
        operation = {'operationId': 'retained-conversion', 'mode': 'cdp_free', 'ownerConfirmed': True}

        def command(action, params):
            return call('browser_command', dict(taskId=task_id, action=action, params=params))

        def convert(choice):
            return command('mode_convert', dict(operation, choice=choice))

        def settle(choice):
            state = convert(choice)
            deadline = time.monotonic() + 25
            while state['phase'] not in ('completed', 'launch_absent') and time.monotonic() < deadline:
                time.sleep(.15)
                state = convert('reconcile')
            return state

        assert convert('prepare')['phase'] == 'prepared'
        self.reject_placement = True
        refused = settle('relaunch')
        assert refused['phase'] == 'launch_absent' and refused['launchAttempts'] == 1, refused['phase']
        assert refused['failure'] == 'browser_reconnect_recovery_target_unavailable', refused['failure']
        assert not browsers() and self.acquisitions == prior
        next_action = refused['failureRecourse']['executableNextAction']
        assert next_action['executable'] and next_action['tool'] == 'browser_command', next_action
        lookup = call(next_action['tool'], next_action['arguments'])
        assert any(op['operationId'] == operation['operationId'] and op['phase'] == 'launch_absent'
                   for op in lookup['operations']), lookup
        self.reject_placement = False
        still_absent = convert('reconcile')
        assert still_absent['phase'] == 'launch_absent' and still_absent['launchAttempts'] == 1
        assert not browsers(), 'read-only reconciliation launched a browser'
        converted = settle('relaunch')
        assert converted['phase'] == 'completed' and converted['launchAttempts'] == 2, converted['phase']
        assert self.acquisitions == prior, 'conversion replayed the independent acquisition'
        assert self.launch_assignments == [self.original['assignment']['assignmentId']] * 2, self.launch_assignments
        assert command('mode', {})['mode'] == 'cdp_free'
        assert len(browsers()) == 1
        destination = request['url'].rsplit('/', 1)[0] + '/check-source'
        command('native_input', {'actions': [{'kind':'key','chord':'ctrl+l'}, {'kind':'text','text':destination}, {'kind':'key','chord':'Return'}]})
        deadline = time.monotonic() + 10
        while not any(r['path'] == '/check-source' for r in get_requests):
            assert time.monotonic() < deadline, 'native input did not navigate the retained browser'
            time.sleep(.05)
        assert outcomes(db) == before, 'the independent acquisition changed during recovery'
        record, = call('browser_command', {'action':'failure_log',
                           'params':{'occurrenceId':failure['occurrenceId']}})['records']
        build = record['buildIdentity']
        manifest = json.loads((root / 's/runtime-host.json').read_text())
        assert build['binarySha256'] == manifest['executableGeneration']
        self.receipt = dict(passed=True, sourceRevision=build['sourceRevision'],
                            binarySha256=build['binarySha256'], firstAttempt='retained_assignment_unavailable',
                            launchAttempts=converted['launchAttempts'], replacementBrowsers=1,
                            readOnlyReconcileLaunches=0, conversionAcquisitions=0,
                            retainedAcquisitionKeys=len(set(prior)), sameAssignment=True,
                            recoveryActionExecuted=True, receivedNativeNavigation=True)


if __name__ == '__main__':
    from profile_duplicate_public import main
    main(scenario_factory=RetainedModeConversion, worker_script=__file__)
