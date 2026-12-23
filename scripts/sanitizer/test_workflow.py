"""Run the selected CLI against a private supervisor on the bound page thread."""

import json
import os
import subprocess
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from gateway import serve
from test_protected import fixture


def invoke(session, operation):
    with TemporaryDirectory() as root:
        socket = Path(root) / "api"
        env = {
            "PATH": os.environ["PATH"],
            "HOME": root,
            "AGENT_BROWSER_SANITIZER_SOCKET": str(socket),
        }
        stop = threading.Event()
        ready = threading.Event()

        def cli(*args):
            reply = subprocess.run(
                [os.environ["P318_CLI"], *args],
                env=env,
                check=False,
                capture_output=True,
                timeout=35,
            )
            if reply.returncode:
                raise ValueError(f"command refused ({reply.returncode})")
            return json.loads(reply.stdout)["result"]

        def run():
            try:
                if ready.wait(5):
                    return operation(cli)
                raise TimeoutError("private socket")
            finally:
                stop.set()

        with ThreadPoolExecutor(1) as pool:
            result = pool.submit(run)
            serve(socket, session, stop, ready=ready)
            return result.result()


class DeliveryTest(unittest.TestCase):
    def test_oversize_does_not_advance_delivery(self):
        with fixture() as (session, _page, _broker):
            dispatch = session.host.dispatch

            def oversize(argv):
                dispatch(argv)
                return "x" * 2_000_000

            session.host.dispatch = oversize
            with self.assertRaises(ValueError):
                invoke(session, lambda cli: cli("snapshot"))
            self.assertIsNone(session.host.last_delivery)
