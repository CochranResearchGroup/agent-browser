"""A browser can open on its confirmed replacement when a peer releases the original."""
import copy
import json
from profile_duplicate_public import main


class PoolTurnover:
    def __init__(self, original, replacement):
        self.original = original
        self.replacement = replacement
        self.acquires = 0
        self.launches = []
        self.receipt = None

    def respond(self, handler, envelope, selected):
        operation = envelope['request']['operation']
        if operation == 'inventory' and self.acquires:
            value = copy.deepcopy(self.replacement['inventory'])
            released = dict(self.original['assignment'], state='released')
            value['assignments'].append(released)
        elif operation == 'windows' and selected is self.original:
            value = self.original['windows']  # The provider fixture has an occupied window.
            assert value['windows']
        else:
            if operation == 'acquire':
                self.acquires += 1
            elif operation == 'launch_environment':
                self.launches.append(selected['assignment']['desktopId'])
            return False
        body = json.dumps(value).encode()
        handler.send_response(200)
        handler.send_header('Content-Type', 'application/json')
        handler.send_header('Content-Length', str(len(body)))
        handler.end_headers()
        handler.wfile.write(body)
        return True

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        opened = call('browser_open', request)
        assert opened['taskId'] and len(browsers()) == 1
        assert self.acquires == 1 and set(self.launches) == {self.replacement['assignment']['desktopId']}
        self.receipt = {'replacementAcquisitions': self.acquires, 'launchedOnReplacement': True}


if __name__ == '__main__':
    main(scenario_factory=PoolTurnover, worker_script=__file__)
