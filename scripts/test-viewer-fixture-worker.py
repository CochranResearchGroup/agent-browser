"""Exercise timeouts and signals with a real wedged worker and detached descendant."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

SUPERVISOR = Path(__file__).with_name('viewer-fixture-worker.py')
WORKER = """
import os, signal, subprocess, sys, time
from pathlib import Path
signal.signal(signal.SIGTERM, signal.SIG_IGN)
detached = subprocess.Popen(['sleep', '60'], start_new_session=True)
Path(sys.argv[1]).write_text(f'{os.getpid()} {detached.pid}')
os.kill(os.getpid(), signal.SIGSTOP)
"""


class WorkerTest(unittest.TestCase):
    def exercise(self, interrupt=False):
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / 'pids'
            # The interrupted parent has the same PID relationship as the fixture
            # runner. Its abrupt exit must also release stopped and detached tasks.
            parent_code = """
import os, subprocess, sys
sys.exit(subprocess.call([sys.executable, sys.argv[1], str(os.getpid()), *sys.argv[2:]]))
"""
            parent = subprocess.Popen([sys.executable, '-c', parent_code, SUPERVISOR,
                                       '60' if interrupt else '1', sys.executable,
                                       '-c', WORKER, receipt], stdout=subprocess.PIPE)
            descriptors = []
            try:
                deadline = time.monotonic() + 4
                while not receipt.exists() and parent.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.02)
                pids = list(map(int, receipt.read_text().split()))
                descriptors = [os.pidfd_open(pid) for pid in pids]
                if interrupt:
                    parent.kill()
                parent.wait(timeout=5)
                self.assertNotEqual(parent.returncode, 0)
                deadline = time.monotonic() + 4
                while any(Path(f'/proc/{pid}').exists() for pid in pids) and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertFalse([pid for pid in pids if Path(f'/proc/{pid}').exists()])
            finally:
                parent.kill()
                parent.wait()
                parent.stdout.close()
                for fd in descriptors:
                    try:
                        signal.pidfd_send_signal(fd, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    finally:
                        os.close(fd)

    def assert_headed_cleanup(self, expire):
        with tempfile.TemporaryDirectory() as directory:
            location = Path(directory) / 'owned'
            probe = (
                "import os,sys,time; from pathlib import Path; "
                "Path(sys.argv[1]).write_text(os.environ['DISPLAY']+'\\n'+os.environ['XAUTHORITY']); "
                "time.sleep(30)"
            )
            worker = subprocess.Popen(['/usr/bin/python3', str(SUPERVISOR), str(os.getpid()), '2' if expire else '20',
                                       '--operator-display', '/usr/bin/python3', '-c', probe, str(location)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                deadline = time.monotonic() + 7
                while not location.exists() and worker.poll() is None and time.monotonic() < deadline:
                    time.sleep(.02)
                self.assertTrue(location.exists(), 'private headed worker did not publish its display')
                display, authority = location.read_text().splitlines()
                native_lock = Path('/tmp/.X' + display.removeprefix(':') + '-lock')
                owned_lock = (native_lock.stat().st_ino, native_lock.read_text())
                self.assertTrue(Path(authority).is_file())
                # The cookie is required to read this private display.
                denied = subprocess.run(['xdotool', 'getdisplaygeometry'], capture_output=True,
                                        env={**os.environ, 'DISPLAY': display, 'XAUTHORITY': '/dev/null'})
                self.assertNotEqual(denied.returncode, 0)
                if not expire:
                    worker.terminate()
                worker.wait(timeout=10)
                self.assertNotEqual(worker.returncode, 0)
                if native_lock.exists():
                    self.assertNotEqual((native_lock.stat().st_ino, native_lock.read_text()), owned_lock)
                self.assertFalse(Path(authority).exists())
            finally:
                if worker.poll() is None:
                    worker.terminate()
                worker.communicate(timeout=10)

    def test_interrupted_headed_worker_releases_display_and_authority(self):
        self.assert_headed_cleanup(expire=False)

    def test_expired_headed_worker_releases_display_and_authority(self):
        self.assert_headed_cleanup(expire=True)

    def test_wedged_worker_expires(self):
        self.exercise()

    def test_parent_exit_releases_worker(self):
        self.exercise(interrupt=True)

    def test_runner_interrupt_reaps_worker_before_provider_cleanup(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            tests = base / 'tests'
            tests.mkdir()
            (tests / 'service_handoff_recovery.py').write_text("""
from pathlib import Path

def run(*args):
    Path(args[args.index('-keyout') + 1]).touch()

class Fixture:
    def __init__(self, args):
        self.directory = args.results
    def setup(self):
        self.run_consumer_workflow()
    def cleanup(self):
        pids = (self.directory / 'pids').read_text().split()
        survivors = [pid for pid in pids if Path(f'/proc/{pid}').exists()]
        (self.directory / 'remaining').write_text(' '.join(survivors))
""")
            node = base / 'node'
            node.write_text('#!' + sys.executable + '\n'
                            + WORKER.replace('sys.argv[1]', "os.environ['AGENT_BROWSER_SMOKE_NATIVE_FIXTURE_HOME'] + '/pids'"))
            node.chmod(0o700)
            results = base / 'results'
            command = [sys.executable, SUPERVISOR.with_name('run-paired-native-viewer.py'),
                       '--remote-view-repo', base, '--results', results,
                       '--display', '1', '--subnet', 'fixture', '--vnc-port', '1']
            for option in ('binary', 'agent-browser', 'chrome', 'vnc-binary', 'vnc-lib'):
                command.extend(['--' + option, base])
            parent = subprocess.Popen(command, env={**os.environ, 'PATH': f"{base}:{os.environ['PATH']}"},
                                      stderr=subprocess.PIPE)
            handles = []
            try:
                receipt = results / 'pids'
                deadline = time.monotonic() + 4
                while not receipt.exists() and parent.poll() is None and time.monotonic() < deadline:
                    time.sleep(0.02)
                handles = [os.pidfd_open(int(pid)) for pid in receipt.read_text().split()]
                parent.terminate()
                parent.wait(timeout=8)
                self.assertNotEqual(parent.returncode, 0)
                self.assertEqual((results / 'remaining').read_text(), '')
            finally:
                parent.kill()
                parent.wait()
                parent.stderr.close()
                for fd in handles:
                    try:
                        signal.pidfd_send_signal(fd, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    finally:
                        os.close(fd)


if __name__ == '__main__':
    unittest.main()
