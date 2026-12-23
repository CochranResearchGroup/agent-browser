use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "agent-browser-service-state-validation-contract-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&path).expect("temporary validation root");
        Self { path }
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn run_validator(state_path: &Path, home: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agent-browser"))
        .args([
            "service",
            "state",
            "validate",
            "--path",
            state_path.to_str().expect("UTF-8 fixture path"),
            "--json",
        ])
        .env("HOME", home)
        .env("AGENT_BROWSER_SOCKET_DIR", home.join("sockets"))
        .output()
        .expect("validator command")
}

#[test]
fn installed_validator_accepts_exact_bytes_without_runtime_writes() {
    let root = TempRoot::new();
    let home = root.path.join("home");
    fs::create_dir(&home).expect("isolated home");
    let state_path = root.path.join("candidate-state.json");
    let state_bytes = br#"{"schemaVersion":"agent-browser.service-state.v2"}"#;
    fs::write(&state_path, state_bytes).expect("candidate state");

    let output = run_validator(&state_path, &home);

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON receipt");
    assert_eq!(response["success"], true);
    assert_eq!(response["data"]["accepted"], true);
    assert_eq!(response["data"]["classification"], "accepted");
    assert_eq!(response["data"]["stateSha256"], sha256(state_bytes));
    assert_eq!(
        response["data"]["parserIdentitySha256"],
        sha256(&fs::read(env!("CARGO_BIN_EXE_agent-browser")).expect("candidate executable"))
    );
    assert_eq!(
        response["data"]["schemaVersion"],
        "agent-browser.service-state-validation.v1"
    );
    assert!(
        fs::read_dir(&home)
            .expect("isolated home listing")
            .next()
            .is_none(),
        "validator wrote under the isolated home"
    );
}

#[test]
fn help_commands_do_not_refresh_or_rewrite_service_state() {
    let root = TempRoot::new();
    let home = root.path.join("home");
    let service = home.join(".agent-browser/service");
    fs::create_dir_all(&service).unwrap();
    let state_path = service.join("state.json");
    let original = br#"{"schemaVersion":"agent-browser.service-state.v2","stateRevision":7}"#;
    fs::write(&state_path, original).unwrap();
    for args in [
        vec!["service", "--help"],
        vec!["service", "-h"],
        vec!["runtime", "--help"],
        vec!["--help", "service"],
        vec!["runtime", "create", "--help"],
        vec!["eval", "--stdin", "--help"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_agent-browser"))
            .args(&args)
            .env("HOME", &home)
            .env("AGENT_BROWSER_SOCKET_DIR", home.join("sockets"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read(&state_path).unwrap(),
            original,
            "{args:?} rewrote Service State"
        );
        let names = fs::read_dir(&service)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert!(
            names
                .iter()
                .all(|name| name == "state.json" || name == "state.json.lock"),
            "{args:?} created authority files: {names:?}"
        );
        assert!(!home.join("sockets").exists(), "{args:?} started a daemon");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn ordinary_reads_migrate_once_without_advancing_service_state() {
    for first in [["service", "resources"], ["runtime", "list"]] {
        let root = TempRoot::new();
        let home = root.path.join("home");
        let service = home.join(".agent-browser/service");
        fs::create_dir_all(&service).unwrap();
        let state = service.join("state.json");
        let original = br#"{"schemaVersion":"agent-browser.service-state.v2","stateRevision":7}"#;
        fs::write(&state, original).unwrap();
        let mut previous = None;
        for _ in 0..2 {
            let output = Command::new(env!("CARGO_BIN_EXE_agent-browser"))
                .args(first)
                .arg("--json")
                .env("HOME", &home)
                .env("AGENT_BROWSER_SOCKET_DIR", home.join("sockets"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{first:?}: {output:?}");
            assert!(!home.join("sockets").exists());
            assert_eq!(fs::read(state.join("legacy/state.json")).unwrap(), original);
            let db = state.join("service.sqlite3");
            let bytes = fs::read(&db).unwrap();
            if let Some(before) = previous.replace(bytes.clone()) {
                assert_eq!(sha256(&before), sha256(&bytes));
            }
            let conn = rusqlite::Connection::open_with_flags(
                db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .unwrap();
            let revision: String = conn
                .query_row("SELECT revision FROM service_revision", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(revision, "7");
        }
    }
}

#[test]
fn installed_validator_returns_exact_hashed_invariant_error() {
    let root = TempRoot::new();
    let home = root.path.join("home");
    fs::create_dir(&home).expect("isolated home");
    let state_path = root.path.join("invalid-state.json");
    let state_bytes = br#"{"schemaVersion":"agent-browser.service-state.v2","profiles":{"expected":{"id":"wrong"}}}"#;
    fs::write(&state_path, state_bytes).expect("invalid candidate state");

    let output = run_validator(&state_path, &home);

    assert_eq!(output.status.code(), Some(1));
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON receipt");
    assert_eq!(response["success"], false);
    assert_eq!(response["data"]["accepted"], false);
    assert_eq!(response["data"]["classification"], "error");
    assert_eq!(response["data"]["error"]["code"], "invariant_error");
    assert_eq!(response["data"]["stateSha256"], sha256(state_bytes));
    assert!(response["data"]["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains("service_state_profile_key_mismatch:expected")));
    assert!(
        fs::read_dir(&home)
            .expect("isolated home listing")
            .next()
            .is_none(),
        "rejected validation wrote under the isolated home"
    );
}

#[test]
fn unknown_subcommand_help_remains_typed_and_read_only() {
    let root = TempRoot::new();
    let output = Command::new(env!("CARGO_BIN_EXE_agent-browser"))
        .args(["service", "not-a-command", "--help", "--json"])
        .env("HOME", &root.path)
        .env("AGENT_BROWSER_SOCKET_DIR", root.path.join("sockets"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["type"], "unknown_subcommand");
    assert!(value["error"].as_str().unwrap().contains("not-a-command"));
    assert!(!root.path.join("sockets").exists());
    assert!(!root.path.join(".agent-browser/service/state.json").exists());
}
