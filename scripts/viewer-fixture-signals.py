"""Signal only the captured Linux process identities in a disposable viewer."""
import os
from pathlib import Path
import signal
import sys


def main(operation, identities):
    signum = {'STOP': signal.SIGSTOP, 'CONT': signal.SIGCONT, 'TERM': signal.SIGTERM}[operation]
    errors = []
    for identity in identities:
        pid_text, start = identity.split(':')
        pid = int(pid_text)
        try:
            # Pin the task before checking its birth time. Signalling the descriptor
            # then stays safe if the task exits between validation and delivery.
            fd = os.pidfd_open(pid)
            try:
                stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
                if stat[19] != start:
                    raise ProcessLookupError('process identity changed')
                signal.pidfd_send_signal(fd, signum)
            finally:
                os.close(fd)
        except (FileNotFoundError, ProcessLookupError) as error:
            if operation == 'STOP':
                errors.append(f'{pid}: {error}')
        except OSError as error:
            errors.append(f'{pid}: {error}')
    if errors:
        raise SystemExit('\n'.join(errors))


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2:])
