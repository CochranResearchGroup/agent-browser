#!/usr/bin/env python3
"""Isolated Xvfb test transport for the real Remote View accessibility helper."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess


def run(*arguments):
    return subprocess.check_output(arguments, text=True, stderr=subprocess.DEVNULL).strip()


def process_identity(pid):
    proc = Path("/proc") / str(pid)
    return dict(pid=pid, uid=proc.stat().st_uid, executable=os.readlink(proc / "exe"),
                boot_id=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                start_token=(proc / "stat").read_text().rsplit(")", 1)[1].split()[19],
                cgroup=next(line.split("::", 1)[1] for line in
                            (proc / "cgroup").read_text().splitlines() if "::" in line))


def current_window():
    xid = run("xdotool", "getactivewindow")
    pid = int(run("xdotool", "getwindowpid", xid))
    native = run("xwininfo", "-id", xid).splitlines()

    def dimension(label):
        return int(next(line.split(":", 1)[1] for line in native if label in line))

    return dict(id=int(xid), active=True, pid=pid, processIdentity=process_identity(pid),
                title=run("xdotool", "getwindowname", xid),
                x=dimension("Absolute upper-left X:"), y=dimension("Absolute upper-left Y:"),
                width=dimension("Width:"), height=dimension("Height:"))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self, status, payload):
        data = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        operation = self.path.removeprefix("/v1/agent-desktop/")
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        identity = dict(desktopId=body["desktopId"], generation=body["expectedGeneration"])
        try:
            window = current_window()
            if operation == "observe":
                width, height = map(int, run("xdotool", "getdisplaygeometry").split())
                self.respond(200, dict(**identity, windows={"windows": [window]},
                                       geometry={"current": dict(width=width, height=height)}))
                return
            if operation not in ("accessibility_find", "accessibility_action"):
                self.respond(400, {"code": "unsupported"})
                return
            if operation == "accessibility_action" and args.block_file.exists():
                self.respond(403, {"code": "automation_input_blocked"})
                return
            if body["windowId"] != window["id"] or body["expectedProcessIdentity"] != window["processIdentity"]:
                self.respond(409, {"code": "focus_conflict"})
                return
            payload = dict(operation=operation.removeprefix("accessibility_"), pid=window["pid"],
                           windowTitle=window["title"], windowBounds=body["expectedWindow"],
                           processIdentity=window["processIdentity"],
                           context=dict(**identity, windowId=window["id"]))
            for key in ("query", "element", "action", "actionName"):
                if key in body:
                    payload[key] = body[key]
            proc = subprocess.run(["/usr/bin/python3", "-I", args.owner_helper],
                                  input=json.dumps(payload), text=True, capture_output=True,
                                  timeout=10, check=True)
            result = json.loads(proc.stdout)
            print(f"{operation}: {result.get('state', result.get('error'))}", flush=True)
            if result.get("error"):
                self.respond(409, {"code": result["error"]})
                return
            self.respond(200, dict(**identity, accessibility=result))
        except (OSError, subprocess.SubprocessError, ValueError, StopIteration):
            self.respond(503, {"code": "fixture_observation_unavailable"})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(__doc__)
    parser.add_argument("--owner-helper", type=Path, required=True)
    parser.add_argument("--origin-file", type=Path, required=True)
    parser.add_argument("--block-file", type=Path, required=True)
    args = parser.parse_args()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    args.origin_file.write_text(f"http://127.0.0.1:{server.server_port}")
    server.serve_forever()
