"""Bound the lifetime of a private Linux worker, including detached browser children."""
from contextlib import contextmanager, nullcontext
import ctypes
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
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


@contextmanager
def operator_display():
    # Keep the authenticated X server outside the browser's killable process
    # group. Closing this bridge lets xvfb-run remove its cookie and Xvfb
    # release its own display lock before the subreaper handles any survivors.
    with tempfile.TemporaryDirectory(prefix='ab-operator-display-') as directory:
        bridge = ("import json,os,sys; print(json.dumps([os.environ['DISPLAY'], "
                  "os.environ['XAUTHORITY']]), flush=True); sys.stdin.read()")
        keeper = subprocess.Popen([
            'xvfb-run', '-a', '-n', '310', '-s', '-screen 0 1600x1200x24 -nolisten tcp -noreset',
            sys.executable, '-c', bridge,
        ], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=sys.stderr,
            start_new_session=True, env={**os.environ, 'TMPDIR': directory}, text=True)
        server_fd = None
        try:
            if not select.select([keeper.stdout], [], [], 10)[0]:
                raise RuntimeError('Private operator display readiness timed out')
            display, authority = json.loads(keeper.stdout.readline())
            number = display.removeprefix(':')
            if not number.isdecimal() or not Path(authority).resolve().is_relative_to(directory):
                raise RuntimeError('Invalid private operator display binding')
            server_pid = int(Path(f'/tmp/.X{number}-lock').read_text())
            server_fd = os.pidfd_open(server_pid)
            if os.getpgid(server_pid) != keeper.pid:
                raise RuntimeError('Private operator display belongs to another process group')
            yield {**os.environ, 'DISPLAY': display, 'XAUTHORITY': authority}
        finally:
            keeper.stdin.close()
            try:
                keeper.wait(timeout=5)
                if server_fd is not None and not select.select([server_fd], [], [], 5)[0]:
                    raise RuntimeError('Private operator X server did not exit')
            except subprocess.TimeoutExpired:
                os.killpg(keeper.pid, signal.SIGTERM)
                keeper.wait(timeout=2)
                raise RuntimeError('Private operator display bridge did not exit')
            finally:
                keeper.stdout.close()
                if server_fd is not None:
                    os.close(server_fd)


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
    headed = command[:1] == ['--operator-display']
    if headed:
        command = command[1:]
    try:
        with operator_display() if headed else nullcontext(None) as environment:
            child = subprocess.Popen(command, start_new_session=True, stdout=sys.stderr, env=environment)
            print(child.pid, flush=True)
            deadline = time.monotonic() + timeout
            try:
                while not interrupted and os.getppid() == parent_pid and time.monotonic() < deadline:
                    try:
                        return child.wait(timeout=0.1)
                    except subprocess.TimeoutExpired:
                        pass
                print('Fixture worker interrupted or timed out', file=sys.stderr)
                return 1
            finally:
                if child.returncode is None:
                    # The unreaped session leader pins this process-group ID.
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait(timeout=5)
    finally:
        reap_descendants()


if __name__ == '__main__':
    sys.exit(supervise(int(sys.argv[1]), float(sys.argv[2]), sys.argv[3:]))
