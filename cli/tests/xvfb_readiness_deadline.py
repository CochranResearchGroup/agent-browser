"""Run the public X11 fixture with a provider that stalls inside a display number."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True)
    parser.add_argument('--chrome', required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        stub = Path(directory) / 'Xvfb'
        stub.write_text(
            '#!/usr/bin/env python3\nimport os, sys, time\n'
            'fd = int(sys.argv[sys.argv.index("-displayfd") + 1])\n'
            'os.write(fd, b"7")\ntime.sleep(16)\n'
        )
        stub.chmod(0o700)
        fixture = Path(__file__).with_name('profile_duplicate_public.py')
        result = subprocess.run(
            [sys.executable, str(fixture), '--binary', args.binary, '--chrome', args.chrome],
            env=dict(os.environ, PATH=directory + os.pathsep + os.environ['PATH']),
            capture_output=True, text=True, timeout=45,
        )
        assert result.returncode != 0
        assert 'Xvfb readiness deadline' in result.stderr, result.stderr[-1200:]


if __name__ == '__main__':
    main()
