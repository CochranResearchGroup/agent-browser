"""Exercise browser_open when a reserved desktop has no working viewer."""
import copy
import json
import threading

from profile_duplicate_public import main


class StaleAssignment:
    exercise_background_maintenance = True

    def __init__(self, original, replacement):
        self.original = original
        self.replacement = replacement
        self.full = False
        self.observed = threading.Event()
        self.acquisitions = 0
        self.releases = 0
        self.launch_targets = []
        self.receipt = None

    def respond(self, handler, envelope, selected):
        operation = envelope['request']['operation']
        if operation == 'acquire':
            self.acquisitions += 1
        elif operation == 'release':
            self.releases += 1
        elif operation == 'launch_environment':
            self.launch_targets.append(selected['assignment']['desktopId'])

        if operation == 'inventory' and self.full:
            status = 200
            value = copy.deepcopy(self.original['inventory'])
            value['policy']['pools']['main']['maximum_reserved'] = 1
            value['pools'][0]['capacity'] = 1
        elif operation == 'observe_assignment' and selected is self.original:
            self.observed.set()
            status = 400
            value = {'schema_version': 1, 'code': 'desktop_join_unavailable',
                     'message': 'desktop viewing target is unavailable', 'retryable': True}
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
        # With room to grow, two background passes must leave the reservation alone.
        for _ in range(2):
            self.observed.clear()
            assert self.observed.wait(30), 'background maintenance did not inspect the assigned desktop'
        assert self.acquisitions == self.releases == 0 and not browsers()

        self.full = True
        refused = rpc('tools/call', {'name': 'browser_open', 'arguments': request}, allow_error=True)['data']
        assert refused['failure']['code'] == 'remote_view_runtime_assignment_unavailable', refused
        assert 'pool limit' in refused['message'] and 'Restore a viewing target' in refused['message'], refused
        assert self.acquisitions == self.releases == 0 and not browsers()

        self.full = False
        opened = call('browser_open', request)
        assert opened['taskId'] and len(browsers()) == 1
        assert self.acquisitions == 1 and self.releases == 0
        assert set(self.launch_targets) == {self.replacement['assignment']['desktopId']}
        self.receipt = {'backgroundAcquisitions': 0, 'fullPoolAcquisitions': 0,
                        'replacementAcquisitions': self.acquisitions, 'launchedBrowsers': len(browsers())}


if __name__ == '__main__':
    main(scenario_factory=StaleAssignment, worker_script=__file__)
