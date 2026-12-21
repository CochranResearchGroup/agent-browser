"""Rehearse first-access migration using synthetic Linux process and profile records."""

import argparse
from contextlib import closing
import errno
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def reconcile(source, rows):
    """Classify every seeded record. Only the known obsolete claim may disappear."""
    counts = dict(preserved=0, transformed=0, safely_retired=0, unresolved=0)
    for family, records in source.items():
        for key, before in records.items():
            after = rows.get((family, key))
            if (family, key) == ("browserProcessIdentities", "session:obsolete"):
                require(after is None, "obsolete process retained")
                counts["safely_retired"] += 1
            elif after == before:
                counts["preserved"] += 1
            elif isinstance(after, dict) and before.items() <= after.items():
                counts["transformed"] += 1
            else:
                counts["unresolved"] += 1
    require(not counts["unresolved"], "unexplained loss or change")
    return counts


def rehearse(binary, root, uncertain):
    home = root / "home"
    agent = home / ".agent-browser"
    state = agent / "service" / "state.json"
    state.parent.mkdir(parents=True)
    env = {"PATH": os.defpath, "HOME": str(home), "AGENT_BROWSER_HOME": str(agent),
           "AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY": "disabled"}
    for key in ("XDG_RUNTIME_DIR", "AGENT_BROWSER_SOCKET_DIR", "TMPDIR"):
        directory = root / key
        directory.mkdir(mode=0o700)
        env[key] = str(directory)

    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    prior = "11111111-1111-4111-8111-111111111111"
    require(boot != prior, "fixture requires a different boot")
    # The same live PID with no identity proof must never be silently discarded.
    identity = {"pid": os.getpid(), "startToken": "unknown"}
    if not uncertain:
        identity["startToken"] = f"linux:{prior}:1"
    claim = "session:uncertain" if uncertain else "session:obsolete"
    source = {
        "profiles": {
            key: {"id": key, "name": key, "accountIds": [key],
                  "targetServiceIds": ["fixture"], "persistent": True}
            for key in ("alpha", "beta")
        },
        "browserProcessIdentities": {
            claim: {"processIdentity": identity, "runtimeProfile": "synthetic"}
        },
    }
    original = json.dumps(source).encode()
    state.write_bytes(original)
    for key in source["profiles"]:
        result = subprocess.run(
            [binary, "--json", "mcp", "read",
             f"agent-browser://profiles/lookup?accountId={key}&targetServiceId=fixture"],
            env=env, cwd=root, capture_output=True, timeout=30, text=True,
        )
        if uncertain:
            require(result.returncode != 0, "uncertain claim did not block activation")
            recovery = json.loads(result.stdout).get("recovery", {})
            require(recovery.get("obstacle") == "service_state_read_failed"
                    and recovery.get("knownEffects") == "none"
                    and recovery.get("priorEffects") == "unknown",
                    "blocked lookup missing recovery information")
            require(str(root) not in result.stdout + result.stderr,
                    "blocked lookup exposed a private path")
            require(state.read_bytes() == original, "blocked source changed")
            return {"blocked_uncertain_claim": True}
        require(result.returncode == 0, "synthetic lookup failed")
        require(json.loads(result.stdout)["data"]["contents"]["selectedProfile"]["id"] == key,
                "independent lookup selected wrong profile")
        require((state / "legacy" / state.name).read_bytes() == original,
                "archived source changed")
        try:
            fd = os.open(state, os.O_WRONLY)
        except OSError as error:
            if error.errno != errno.EISDIR:
                raise
        else:
            os.close(fd)
            raise RuntimeError("legacy path still writable")
        database = (state / "service.sqlite3").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(database, uri=True)) as db:
            rows = {(family, name): json.loads(body) for family, name, body in
                    db.execute("SELECT family,id,body FROM service_records WHERE kind='map'")}
        report = reconcile(source, rows)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    binary = parser.parse_args().bin.resolve(strict=True)
    with TemporaryDirectory(prefix="sqlite-rehearsal-") as scratch:
        root = Path(scratch)
        result = rehearse(binary, root / "valid", False)
        result.update(rehearse(binary, root / "blocked", True))
        print(json.dumps(result, sort_keys=True))
