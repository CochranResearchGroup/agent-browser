"""A browser open can recover an earlier desktop after a transient observation failure."""
import socket
from profile_duplicate_public import main


class TransientPool:
    def __init__(self, original, replacement):
        self.original = original
        self.replacement = replacement
        self.acquires = 0
        self.interrupted = False
        self.launches = []
        self.receipt = None

    def respond(self, handler, envelope, selected):
        operation = envelope['request']['operation']
        if operation == 'observe_assignment':
            if selected is self.original and self.interrupted:
                return False
            self.interrupted = True
            handler.connection.shutdown(socket.SHUT_RDWR)
            handler.close_connection = True
            return True
        if operation == 'acquire':
            self.acquires += 1
        elif operation == 'launch_environment':
            self.launches.append(selected['assignment']['desktopId'])
        return False

    def exercise(self, root, request, rpc, call, restart_owner, browsers, get_requests):
        opened = call('browser_open', request)
        assert opened['taskId'] and len(browsers()) == 1
        assert self.acquires == 1 and set(self.launches) == {self.original['assignment']['desktopId']}
        self.receipt = {'replacementAcquisitions': self.acquires, 'recoveredOriginal': True}


if __name__ == '__main__':
    main(scenario_factory=TransientPool, worker_script=__file__)
