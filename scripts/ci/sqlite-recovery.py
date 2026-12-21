"""No-launch recovery smoke for one supplied Linux candidate executable."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import select
import signal
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory


PROFILE_ID = "recovery-fixture"
PROFILE_NAME = "Recovery fixture"
ARCHIVED_REVISION = 21


class RecoveryFixture:
    def __init__(self, root, binary):
        self.root = root
        self.binary = binary
        # Use an allowlist so inherited browser, provider and ingress settings
        # cannot redirect a command to an existing runtime.
        self.env = {
            "PATH": os.defpath,
            "LANG": "C",
            "HOME": str(root / "home"),
            "AGENT_BROWSER_EXTERNAL_BROWSER_DISCOVERY": "disabled",
        }
        for variable in (
            "XDG_CACHE_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_RUNTIME_DIR",
            "XDG_STATE_HOME",
            "AGENT_BROWSER_SOCKET_DIR",
            "TMPDIR",
        ):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            self.env[variable] = str(directory)
        self.agent_home = root / "home" / ".agent-browser"
        self.env["AGENT_BROWSER_HOME"] = str(self.agent_home)
        self.state = self.agent_home / "service" / "state.json"
        self.state.parent.mkdir(parents=True, mode=0o700)
        self.database = self.state / "service.sqlite3"
        self.backup = self.state / "service.sqlite3.recovery.json"
        self.archive = self.state / "legacy" / self.state.name
        self.legacy = json.dumps({
            "stateRevision": ARCHIVED_REVISION,
            "profiles": {PROFILE_ID: {"id": PROFILE_ID, "name": PROFILE_NAME}},
        }).encode()
        self.state.write_bytes(self.legacy)

    def cli(self, *arguments):
        result = subprocess.run(
            [str(self.binary), "--json", *arguments],
            cwd=self.root,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert result.returncode == 0, (arguments, result)
        payload = json.loads(result.stdout)
        assert payload["success"] is True, (arguments, payload)
        return payload["data"]

    def inspect(self, *flags):
        return self.cli("service", "recover", *flags)

    def read_profile(self, *, allow_busy=False, expected_obstacle=None):
        messages = [
            {
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "sqlite-recovery", "version": "1"},
                },
            },
            {"method": "notifications/initialized"},
            {
                "id": 2,
                "method": "resources/read",
                "params": {"uri": "agent-browser://profiles"},
            },
        ]
        result = subprocess.run(
            [str(self.binary), "mcp", "serve"],
            cwd=self.root,
            env=self.env,
            input="".join(json.dumps({"jsonrpc": "2.0", **message}) + "\n" for message in messages),
            capture_output=True,
            text=True,
            timeout=15,
            check=True,
        )
        responses = [json.loads(line) for line in result.stdout.splitlines()]
        responses = {response["id"]: response for response in responses if "id" in response}
        assert "result" in responses[1], responses
        response = responses[2]
        if "error" in response:
            remedy = response["error"]["data"]["recovery"]
            assert remedy["knownEffects"] == "none", response
            assert remedy["priorEffects"] == "unknown", response
            assert remedy["nextAction"] == "agent-browser service recover --json", response
            if expected_obstacle:
                assert remedy["obstacle"] == expected_obstacle, response
            else:
                assert allow_busy and remedy["obstacle"] == "service_state_busy", response
            return False

        assert expected_obstacle is None, response
        content = json.loads(response["result"]["contents"][0]["text"])
        profiles = {profile["id"]: profile for profile in content["profiles"]}
        assert profiles[PROFILE_ID]["name"] == PROFILE_NAME, profiles
        return True

    def read_db(self):
        return closing(sqlite3.connect(self.database.as_uri() + "?mode=ro", uri=True))

    def change_db(self, statement):
        with closing(sqlite3.connect(self.database)) as db, db:
            assert db.execute(statement, (PROFILE_ID,)).rowcount == 1, statement

    def assert_retained(self):
        assert self.state.is_dir(), "SQLite authority was replaced"
        assert self.archive.read_bytes() == self.legacy, "retained legacy bytes changed"


def check_cutover_and_backup(fixture):
    before = fixture.inspect()
    assert before["obstacle"] == "legacy_primary_readable", before
    assert fixture.state.read_bytes() == fixture.legacy

    # Two fresh processes race the same first access. Subsequent calls read
    # through independent process initialization each time.
    with ThreadPoolExecutor(max_workers=2) as executor:
        reads = [executor.submit(fixture.read_profile, allow_busy=True) for _ in range(2)]
        completed = [read.result() for read in reads]
        assert any(completed), "both concurrent readers were refused"
    fixture.read_profile()
    fixture.assert_retained()
    baseline = fixture.inspect()
    assert baseline["obstacle"] == "sqlite_primary_readable", baseline
    assert baseline["backup"]["health"] == "verified", baseline
    assert baseline["backupCurrentness"] == "corroborated", baseline
    assert baseline["backup"]["afterRevision"] == ARCHIVED_REVISION, baseline
    assert baseline["backup"]["throughRevision"] == ARCHIVED_REVISION, baseline
    fixture.read_profile()

    backup = fixture.backup.read_bytes()
    generation = baseline["backup"]["generation"]
    assert generation == json.loads(backup)["checksum"], baseline
    fixture.backup.unlink()
    missing = fixture.inspect()
    assert missing["backup"]["health"] == "absent", missing
    assert missing["obstacle"] == "sqlite_primary_readable", missing
    fixture.backup.write_bytes(b"interrupted fixture backup")
    corrupt = fixture.inspect()
    assert corrupt["backup"]["health"] == "corrupt", corrupt
    assert corrupt["backupCurrentness"] == "unknown", corrupt
    fixture.read_profile()
    fixture.backup.write_bytes(backup)
    assert fixture.inspect() == baseline
    print(f"Concurrent first access verified recovery generation {generation} at revision {ARCHIVED_REVISION}.")
    print("Backup loss and corruption are visible while the primary remains readable.")


def check_busy_and_interrupted_writer(fixture):
    # BEGIN EXCLUSIVE gives a live lock oracle. Cache spill forces a real
    # rollback journal with changed main-file pages before killing the child.
    writer_code = """
import sqlite3
import sys
db = sqlite3.connect(sys.argv[1])
assert db.execute("PRAGMA journal_mode=DELETE").fetchone() == ("delete",)
db.execute("PRAGMA cache_size=8")
db.execute("BEGIN EXCLUSIVE")
db.execute("UPDATE service_records SET body=? WHERE family='profiles' AND id=?",
           ('"' + 'x' * (1024 * 1024) + '"', sys.argv[2]))
print("ready", flush=True)
sys.stdin.read()
"""
    before = fixture.database.read_bytes()
    backup = fixture.backup.read_bytes()
    with fixture.read_db() as db:
        committed = list(db.iterdump())
    writer = subprocess.Popen(
        [sys.executable, "-c", writer_code, str(fixture.database), PROFILE_ID],
        cwd=fixture.root,
        env=fixture.env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        # The writer's data is generated only in this disposable database.
        ready, _, _ = select.select([writer.stdout], [], [], 10)
        assert ready and writer.stdout.readline() == "ready\n", "writer fixture did not acquire lock"
        journal = fixture.database.with_name(fixture.database.name + "-journal")
        assert journal.exists(), "writer did not create a rollback journal"
        assert fixture.database.read_bytes() != before, "writer did not spill to the main file"
        busy = fixture.inspect("--restore")
        assert busy["obstacle"] == "sqlite_primary_busy", busy
        assert busy["candidate"] is None and busy["knownEffects"] == "none", busy
        fixture.read_profile(expected_obstacle="service_state_busy")
        writer.kill()
        assert writer.wait(timeout=10) == -signal.SIGKILL
        assert journal.exists(), "abrupt exit did not leave a rollback journal"
        fixture.read_profile()
        assert not journal.exists(), "normal profile lookup did not unwind the interrupted write"
        # SQLite can reuse free pages during an interrupted transaction.
        # Verify every committed table and index definition after rollback.
        with fixture.read_db() as db:
            assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
            assert list(db.iterdump()) == committed, "committed database changed after recovery"
        assert fixture.backup.read_bytes() == backup
        fixture.read_profile()
        fixture.assert_retained()
    finally:
        if writer.poll() is None:
            writer.kill()
        writer.communicate(timeout=10)
    print("Live writer contention was diagnosed. Fresh access recovered the interrupted write.")


def check_integrity_and_staging(fixture):
    fixture.change_db("UPDATE service_records SET body='null' WHERE family='profiles' AND id=?")
    with fixture.read_db() as db:
        assert db.execute("PRAGMA quick_check").fetchone() == ("ok",)
    damaged = fixture.database.read_bytes()
    inspected = fixture.inspect()
    assert inspected["obstacle"] == "sqlite_primary_unreadable", inspected
    assert inspected["configurationContinuation"] == "exact_committed_rows_reconstructible", inspected
    assert inspected["priorEffects"] == "unknown", inspected
    fixture.read_profile()
    assert fixture.database.read_bytes() == damaged, "read discarded corruption evidence"

    restored = fixture.inspect("--restore")
    assert restored["candidate"] and restored["knownEffects"] == "configuration_candidate_staged", restored
    candidate = Path(restored["candidate"])
    assert candidate.is_relative_to(fixture.state) and candidate != fixture.database, restored
    assert candidate.is_file(), restored
    with closing(sqlite3.connect(candidate.as_uri() + "?mode=ro", uri=True)) as db:
        assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        registration = db.execute(
            "SELECT body FROM registrations WHERE id=?", (PROFILE_ID,)
        ).fetchone()
        assert registration and json.loads(registration[0])["name"] == PROFILE_NAME
    assert fixture.inspect("--restore") == restored
    assert fixture.database.read_bytes() == damaged, "staging replaced the selected database"
    fixture.assert_retained()

    fixture.backup.write_bytes(b"corrupt generation")
    refused = fixture.inspect("--restore")
    assert refused["candidate"] is None and refused["priorEffects"] == "unknown", refused
    assert refused["configurationContinuation"] == "unverified", refused
    assert refused["backup"]["health"] == "corrupt", refused
    assert refused["nextAction"], refused
    fixture.read_profile(expected_obstacle="service_state_read_failed")
    assert fixture.database.read_bytes() == damaged

    damaged_header = b"SQLite format 3\x00"
    fixture.database.write_bytes(damaged_header)
    physically_unreadable = fixture.inspect("--restore")
    assert physically_unreadable["obstacle"] == "sqlite_primary_unreadable", physically_unreadable
    assert physically_unreadable["candidate"] is None, physically_unreadable
    assert physically_unreadable["knownEffects"] == "none", physically_unreadable
    assert fixture.database.read_bytes() == damaged_header
    fixture.assert_retained()
    print("Physical and record-level integrity failures were detected. Staging preserved authority bytes.")


def executable_digest(binary):
    with binary.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def main():
    if sys.flags.optimize:
        raise RuntimeError("fixture assertions must be enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True, type=Path)
    binary = parser.parse_args().bin
    if sys.platform != "linux" or not binary.is_absolute() or not binary.is_file() or not os.access(binary, os.X_OK):
        parser.error("supply an absolute executable candidate path on Linux")
    before = executable_digest(binary)
    with TemporaryDirectory(prefix="ab-sqlite-recovery-") as temporary:
        fixture = RecoveryFixture(Path(temporary), binary)
        check_cutover_and_backup(fixture)
        check_busy_and_interrupted_writer(fixture)
        check_integrity_and_staging(fixture)
    assert executable_digest(binary) == before, "candidate changed during the gate"
    print(f"SQLite recovery gate passed for candidate SHA-256 {before}")


if __name__ == "__main__":
    main()
