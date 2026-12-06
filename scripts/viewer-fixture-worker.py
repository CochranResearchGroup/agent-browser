"""Bound the lifetime of a private Linux worker, including detached browser children."""
import ctypes
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def reap_descendants():
    # This dedicated subreaper has no provider or unrelated child processes.
    # Killing direct children adopts their children. A PID cannot be reused
    # before this single-threaded parent reaps it.
    deadline = time.monotonic() + 5
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        children = Path('/proc/thread-self/children').read_text().split()
        for pid in children:
            os.kill(int(pid), signal.SIGKILL)
        if time.monotonic() > deadline:
            raise RuntimeError(f'Worker cleanup deadline, remaining child PIDs: {children}')
        time.sleep(0.02)


def supervise(parent_pid, timeout, command):
    # PR_SET_CHILD_SUBREAPER captures Chrome or daemon children that start a
    # separate process group and then lose their parent during interruption.
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), 'Cannot become fixture child subreaper')
    interrupted = False

    def interrupt(*_):
        nonlocal interrupted
        interrupted = True

    signal.signal(signal.SIGTERM, interrupt)
    signal.signal(signal.SIGINT, interrupt)
    child = subprocess.Popen(command, start_new_session=True, stdout=sys.stderr)
    try:
        print(child.pid, flush=True)
        deadline = time.monotonic() + timeout
        while not interrupted and os.getppid() == parent_pid and time.monotonic() < deadline:
            try:
                return child.wait(timeout=0.1)
            except subprocess.TimeoutExpired:
                pass
        print('Fixture worker interrupted or timed out', file=sys.stderr)
        return 1
    finally:
        try:
            if child.returncode is None:
                # The unreaped session leader pins this process-group ID.
                os.killpg(child.pid, signal.SIGKILL)
                child.wait(timeout=5)
        finally:
            reap_descendants()


if __name__ == '__main__':
    sys.exit(supervise(int(sys.argv[1]), float(sys.argv[2]), sys.argv[3:]))
