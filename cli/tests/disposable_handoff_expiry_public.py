"""Prove an expired disposable invitation leaves an open Chrome window receptive to physical input."""
import json
import os
from pathlib import Path
import subprocess
import time
from urllib.parse import urljoin

from profile_duplicate_public import main


WEEK = 7 * 24 * 60 * 60 * 1000
CREATED = 1_800_000_000_000

# The private service client's MCP exchange uses controlled observed time. The
# browser, handoff producer, dashboard inspector and X11 window are real.
CLOCK_CLIENT = '''#!/usr/bin/env python3
from datetime import datetime, timezone
import json
from pathlib import Path
import sys
for line in sys.stdin:
    request = json.loads(line)
    if request.get("method") != "tools/call":
        continue
    now = int((Path(__file__).parent / "fixture-utc").read_text())
    utc = datetime.fromtimestamp(now / 1000, timezone.utc).isoformat().replace("+00:00", "Z")
    observation = {
        "contract_version": "2.0", "epoch": "92de1254-167a-46ac-82a5-1a26d004c9f9",
        "status": "qualified_live", "bound": "finite", "authentication": "NTS-verified",
        "measurement": {"counter": str(now), "frequency_hz": "1000"},
        "estimate": {"earliest_utc": utc, "latest_utc": utc}
    }
    result = {"content": [{"type": "text", "text": json.dumps(observation)}]}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
'''


class DisposableExpiry:
    def __init__(self, _original, _replacement):
        self.receipt = None

    def configure_environment(self, root, env):
        self.clock = root / "fixture-utc"
        self.clock.write_text(str(CREATED))
        client = root / "fixture-time-client"
        client.write_text(CLOCK_CLIENT)
        client.chmod(0o700)
        env["AGENT_BROWSER_STABLE_TIME_BINARY"] = str(client)

    def respond(self, *_):
        return False

    def serve_page(self, handler):
        if handler.path != "/handoff-click":
            return False
        handler.send_response(200)
        handler.send_header("Content-Type", "text/html")
        handler.end_headers()
        handler.wfile.write(b'<!doctype html><title>Handoff input fixture</title>'
                            b'<a href="/check-source" style="position:fixed;inset:0">Continue</a>')
        return True

    def exercise(self, root, request, _rpc, call, _restart_owner, browsers, requests):
        del request["profile"]
        request.update(profileMode="disposable", url=urljoin(request["url"], "/handoff-click"))
        task = call("browser_open", request)
        invite = call("browser_handoff", dict(taskId=task["taskId"], interaction="interactive"))
        assert invite["handoffExpiresAtMs"] == CREATED + WEEK
        call("dashboard_ready", {})

        def lifetime(operation, **options):
            return call("dashboard_service_request", dict(
                action="service_remote_view_handoff_resolve", serviceName="fixture",
                agentName="fixture", taskName="Inspect handoff lifetime",
                params=dict(handoffId=invite["handoffId"], handoffOperation=operation, **options),
            ))

        assert lifetime("inspect")["expired"] is False
        extended = lifetime("extend", ttlMs=2 * WEEK)
        assert extended["expiresAtMs"] == CREATED + 2 * WEEK
        self.clock.write_text(str(CREATED + 2 * WEEK))
        assert lifetime("inspect")["expired"] is True
        ((pid, _),) = browsers()
        environment = Path("/proc", str(pid), "environ").read_bytes().split(b"\0")
        display = next(item[8:].decode() for item in environment if item.startswith(b"DISPLAY="))
        x11 = dict(os.environ, DISPLAY=display, XAUTHORITY=str(root / "Xauthority"))

        def xdo(*command):
            return subprocess.check_output(["xdotool", *command], env=x11, text=True, timeout=4).strip()

        window = xdo("search", "--onlyvisible", "--pid", str(pid)).splitlines()[0]
        xdo("windowactivate", "--sync", window)
        bounds = dict(line.split("=", 1) for line in xdo("getwindowgeometry", "--shell", window).splitlines())
        assert not any(row["path"] == "/check-source" for row in requests)
        xdo("mousemove", "--window", window, str(int(bounds["WIDTH"]) // 2),
            str(int(bounds["HEIGHT"]) // 2), "click", "1")
        deadline = time.monotonic() + 5
        while not any(row["path"] == "/check-source" for row in requests):
            assert time.monotonic() < deadline, "Chrome did not receive the fixture click after expiry"
            time.sleep(.02)
        assert browsers()[0][0] == pid
        assert lifetime("set_link_lifetime", ttlMs=0)["expiresAtMs"] is None
        assert lifetime("inspect")["expired"] is False
        self.receipt = dict(defaultLifetimeMs=WEEK, extendedLifetimeMs=2 * WEEK, keptPerpetual=True,
                            physicalX11ClickAfterExpiry=True, sameChromePid=True)


if __name__ == "__main__":
    main(DisposableExpiry, __file__)
