import os
from pathlib import Path
import subprocess
import sys
import unittest

HELPER = Path(__file__).with_name('viewer-fixture-signals.py')


class FixtureSignalsTest(unittest.TestCase):
    def test_restore_survivor_after_exit_and_skip_changed_identity(self):
        children = [subprocess.Popen(['sleep', '60']) for _ in range(3)]
        try:
            identities = [f"{p.pid}:{Path(f'/proc/{p.pid}/stat').read_text().rsplit(')', 1)[1].split()[19]}" for p in children]
            subprocess.run([sys.executable, HELPER, 'STOP', *identities], check=True)
            for p in children:
                self.assertTrue(os.WIFSTOPPED(os.waitpid(p.pid, os.WUNTRACED)[1]))
            children[0].kill()
            children[0].wait()
            subprocess.run([sys.executable, HELPER, 'CONT', identities[0],
                            f'{children[1].pid}:0', identities[2]], check=True)
            self.assertTrue(os.WIFCONTINUED(os.waitpid(children[2].pid, os.WCONTINUED | os.WNOHANG)[1]))
            self.assertIn('T (stopped)', Path(f'/proc/{children[1].pid}/status').read_text())
        finally:
            for p in children:
                p.kill()
                p.wait()


if __name__ == '__main__':
    unittest.main()
