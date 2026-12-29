use super::*;
use agent_browser_service_model::{
    BrowserActivityRecord, BrowserIdleRetirementCustodyStore, BrowserNavigationRecord,
    BrowserTabEndReason, BrowserTaskOperation, BrowserTaskOperationState, ManagedBrowserInstance,
    SessionEndReason, TerminalBrowserSession, TerminalBrowserTab,
};
use serde_json::{json, Value};

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("agent-browser-schema9-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn schema9_fixture(path: &Path, state: &BrowserSessionState) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA user_version=9;
         CREATE TABLE state_documents(kind TEXT PRIMARY KEY, schema_version TEXT NOT NULL, json TEXT NOT NULL);
         CREATE TABLE runtime_metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE selection_live(kind TEXT PRIMARY KEY, schema_version TEXT NOT NULL, json TEXT NOT NULL);
         CREATE TABLE selection_links(id TEXT PRIMARY KEY, tab_id TEXT NOT NULL, record TEXT NOT NULL);
         CREATE TRIGGER selection_on_delete AFTER DELETE ON state_documents WHEN OLD.kind='browser_session_state'
             BEGIN DELETE FROM selection_live; DELETE FROM selection_links; END;",
    ).unwrap();
    db.execute(
        "INSERT INTO state_documents VALUES('browser_session_state',?1,?2)",
        params![
            BROWSER_SESSION_STATE_SCHEMA_V1,
            serde_json::to_string(state).unwrap()
        ],
    )
    .unwrap();
    db
}

#[test]
fn runtime_host_migrates_v9_history_only_after_client_refusal_and_keeps_verified_backup() {
    let directory = TempDirectory::new();
    let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
    let mut expected = BrowserSessionState::default();
    let link = serde_json::from_value(serde_json::json!({
        "id":"opaque-link", "sessionId":"ended-task", "tabId":"expired-tab",
        "createdAtMs":100, "expiresAtMs":null, "targetExpired":true,
        "resume":{"sessionName":"original-task","profileId":"profile-a","disposablePolicyId":null,
            "url":"https://example.invalid/resume"}
    }))
    .unwrap();
    expected
        .remote_view_tab_handoffs
        .insert("opaque-link".into(), link);
    expected.tab_history.push(TerminalBrowserTab {
        id: "expired-tab".into(),
        target_id: "original-target".into(),
        browser_id: "browser-a".into(),
        session_id: "ended-task".into(),
        profile_id: "profile-a".into(),
        created_at_ms: 10,
        last_activity_at_ms: 50,
        closed_at_ms: 75,
        reason: BrowserTabEndReason::ExplicitClose,
        session_end_reason: Some(SessionEndReason::ExplicitClose),
    });
    expected.session_history.push(TerminalBrowserSession {
        id: "ended-task".into(),
        name: "original-task".into(),
        profile_id: "profile-a".into(),
        browser_id: "browser-a".into(),
        created_at_ms: 10,
        last_activity_at_ms: 50,
        ended_at_ms: 75,
        reason: SessionEndReason::ExplicitClose,
    });
    let visit = BrowserNavigationRecord {
        profile_id: "profile-a".into(),
        session_id: "ended-task".into(),
        browser_id: "browser-a".into(),
        tab_id: "expired-tab".into(),
        target_id: "original-target".into(),
        url: "https://example.invalid/visited".into(),
        visited_at_ms: 42,
        incident_ids: Vec::new(),
    };
    expected.navigation_history.extend([visit.clone(), visit]);
    let original = schema9_fixture(&database, &expected);
    let activity = BrowserActivityRecord {
        id: "5cf45478-9c09-4df4-8f5e-56c74e984154".into(),
        browser: ManagedBrowserInstance {
            id: "browser-a".into(),
            profile_id: "profile-a".into(),
            pid: 12345,
            cdp_endpoint: String::new(),
            desktop: None,
            active_session_ids: Vec::new(),
        },
        acknowledged: false,
        process_identity: None,
        original_ended: false,
    };
    original
        .execute(
            "INSERT INTO state_documents VALUES('browser_idle_retirement_custody', ?1, ?2)",
            params![
                "agent-browser.browser-idle-retirement-custody.v1",
                json!({"records": {}, "activities": {(activity.id.clone()): activity}}).to_string()
            ],
        )
        .unwrap();
    let publications =
        json!([{"id":"last","receipt":"opaque"},{"id":"older","receipt":"retained"}]);
    original
        .execute(
            "INSERT INTO state_documents VALUES('browser_activity_publications', ?1, ?2)",
            params![
                "agent-browser.browser-activity-publications.v1",
                publications.to_string()
            ],
        )
        .unwrap();
    let control = directory.path().join(format!(
        "host-control-{:x}.json",
        Sha256::digest(b"browser-a")
    ));
    let control_bytes = br#"{"epoch":7,"human":true,"pauseReads":true,"awaitingObservation":false,"actor":"operator","reason":"paused","flights":{"original":"dispatched"},"owners":{},"audit":[{"event":"fixture"}]}"#;
    fs::write(&control, control_bytes).unwrap();
    let return_key = control.with_extension("return-key");
    let key_bytes = b"synthetic opaque return key fixture";
    fs::write(&return_key, key_bytes).unwrap();

    assert_eq!(
        BrowserSessionSqliteStore::open_read_only(&database)
            .err()
            .as_deref(),
        Some("browser_runtime_migration_required:9")
    );
    assert!(!directory
        .path()
        .join(BROWSER_RUNTIME_BACKUP_DIRECTORY)
        .exists());

    runtime_migration::migrate_existing(&database).unwrap();
    let mut current = BrowserSessionSqliteStore::open_read_only(&database).unwrap();
    assert_eq!(current.load_session_state().unwrap(), expected);
    assert_eq!(current.browser_activity_records().unwrap(), vec![activity]);
    let migrated: String = current.connection.query_row(
        "SELECT json_group_array(json(receipt)) FROM (SELECT receipt FROM browser_activity_receipts ORDER BY sequence)",
        [],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&migrated).unwrap(),
        publications
    );
    let flight: String = current
        .connection
        .query_row(
            "SELECT state FROM browser_flights WHERE request='original'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(flight, "dispatched");
    let documents: i64 = current.connection.query_row(
        "SELECT count(*) FROM state_documents WHERE kind IN ('browser_session_state','browser_activity_publications')",
        [],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(documents, 0);
    assert_eq!(
        validate_runtime_schema_with_max(&original, 9).unwrap_err(),
        "browser_runtime_database_schema_unsupported:10"
    );

    let backup_root = directory.path().join(BROWSER_RUNTIME_BACKUP_DIRECTORY);
    let backups = || {
        fs::read_dir(&backup_root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()
    };
    let paths = backups();
    assert_eq!(paths.len(), 1);
    let backup = Connection::open_with_flags(
        paths[0].join(BROWSER_RUNTIME_DATABASE_FILENAME),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        backup
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        9
    );
    let backup_control = paths[0].join(control.file_name().unwrap());
    assert_eq!(fs::read(&backup_control).unwrap(), control_bytes);
    assert_eq!(
        fs::read(paths[0].join(return_key.file_name().unwrap())).unwrap(),
        key_bytes
    );
    let manifest: Value = read_json(&paths[0].join(BROWSER_RUNTIME_BACKUP_MANIFEST)).unwrap();
    let backup_database = paths[0].join(BROWSER_RUNTIME_DATABASE_FILENAME);
    assert_eq!(
        manifest["files"][BROWSER_RUNTIME_DATABASE_FILENAME]["sha256"],
        sha256_file(&backup_database).unwrap()
    );
    assert_eq!(
        manifest["files"][control.file_name().unwrap().to_str().unwrap()]["sha256"],
        sha256_file(&backup_control).unwrap()
    );
    let mut writer = BrowserSessionSqliteStore::open(directory.path()).unwrap();
    let completed = BrowserTaskOperation {
        request_id: "new-request-after-schema10".into(),
        task_id: "new-original-task".into(),
        profile_id: "profile-a".into(),
        browser_id: "browser-a".into(),
        tab_id: "tab-now".into(),
        target_id: "target-now".into(),
        process_pid: 12345,
        process_identity: None,
        control_epoch: 7,
        action: "click".into(),
        fingerprint: "synthetic-fingerprint".into(),
        state: BrowserTaskOperationState::OwnerAcknowledged,
        created_at_ms: 100,
        completed_at_ms: Some(110),
        evidence_references: BTreeMap::new(),
    };
    writer
        .write_rows(|db| {
            task_store::put_action(db, &completed)?;
            Ok(true)
        })
        .unwrap();
    let rejected = verify_sqlite_backup(&backup_database).unwrap_err();
    assert!(
        rejected.starts_with("browser_runtime_backup_prior_schema_refused:9"),
        "{rejected}"
    );
    let restore = crate::commands::parse_command(
        &[
            "service".into(),
            "runtime-backup".into(),
            "restore".into(),
            backup_database.to_string_lossy().into(),
        ],
        &crate::flags::parse_flags(&[]),
    )
    .unwrap_err();
    assert!(
        matches!(restore, crate::commands::ParseError::InvalidValue { message, .. }
        if message.contains("Retain the recorded action outcomes and repair forward"))
    );
    assert_eq!(
        writer
            .recorded_task_operation(&completed.task_id, &completed.request_id)
            .unwrap(),
        Some(completed)
    );
    runtime_migration::migrate_existing(&database).unwrap();
    assert_eq!(
        backups(),
        paths,
        "a successful migration must not publish another backup"
    );
}

fn assert_schema9_unchanged(db: &Connection, raw_before: &str) {
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        9
    );
    let json: String = db
        .query_row(
            "SELECT json FROM state_documents WHERE kind='browser_session_state'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(json, raw_before);
    let new_rows: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE name IN ('session_records','session_metadata','browser_control','activity_reservations')",
        [],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(new_rows, 0);
}

#[test]
fn runtime_host_migration_refuses_unqualified_hosts_and_preserves_concurrent_commits() {
    let directory = TempDirectory::new();
    let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
    let before = BrowserSessionState::default();
    let mut old_writer = schema9_fixture(&database, &before);
    let denied = runtime_migration::migrate(
        &database,
        || Err("previous_host_not_stopped".into()),
        |_| panic!("migration must stop before a backup"),
    );
    assert_eq!(denied.unwrap_err(), "previous_host_not_stopped");

    let transaction = old_writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let committed = BrowserSessionState {
        next_session_sequence: 43,
        ..before.clone()
    };
    transaction
        .execute(
            "UPDATE state_documents SET json=?1 WHERE kind='browser_session_state'",
            [serde_json::to_string(&committed).unwrap()],
        )
        .unwrap();
    let refused = runtime_migration::migrate_existing(&database).unwrap_err();
    assert!(refused.starts_with("browser_runtime_migration_writer_unavailable:"));
    assert!(!directory
        .path()
        .join(BROWSER_RUNTIME_BACKUP_DIRECTORY)
        .exists());
    transaction.commit().unwrap();

    old_writer.busy_timeout(Duration::ZERO).unwrap();
    runtime_migration::migrate(
        &database,
        || Ok(()),
        |stage| {
            if stage == runtime_migration::MigrationStage::BackupVerified {
                assert_schema9_unchanged(&old_writer, &serde_json::to_string(&committed).unwrap());
                let busy = old_writer
                    .execute("UPDATE state_documents SET json='{}'", [])
                    .unwrap_err();
                assert_eq!(
                    busy.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy)
                );
            }
            Ok(())
        },
    )
    .unwrap();
    let readback = BrowserSessionSqliteStore::open_read_only(&database).unwrap();
    assert_eq!(readback.load_session_state().unwrap(), committed);
}

#[test]
fn runtime_host_migration_rejects_unaccounted_or_damaged_records() {
    for bad in [
        r#"{"schemaVersion":"agent-browser.browser-session-state.v1","nextSessionSequence":1,"nextSessionSequence":2}"#,
        r#"{"malformedJSON":"#,
    ] {
        let directory = TempDirectory::new();
        let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
        let original = schema9_fixture(&database, &BrowserSessionState::default());
        original
            .execute(
                "UPDATE state_documents SET json=?1 WHERE kind='browser_session_state'",
                [bad],
            )
            .unwrap();
        let failed = runtime_migration::migrate_existing(&database).unwrap_err();
        assert!(
            matches!(
                failed.as_str(),
                "browser_runtime_migration_duplicate_record_key"
                    | "browser_runtime_migration_document_invalid"
            ),
            "{failed}"
        );
        assert_schema9_unchanged(&original, bad);
    }
    let directory = TempDirectory::new();
    let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
    let original = schema9_fixture(&database, &BrowserSessionState::default());
    original
        .execute(
            "DELETE FROM state_documents WHERE kind='browser_session_state'",
            [],
        )
        .unwrap();
    assert_eq!(
        runtime_migration::migrate_existing(&database).unwrap_err(),
        "browser_runtime_migration_session_missing"
    );
    assert_eq!(
        original
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        9
    );
}

#[test]
fn runtime_host_migration_preserves_v9_when_legacy_control_changes_during_copy() {
    let directory = TempDirectory::new();
    let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
    let state = BrowserSessionState::default();
    let original = schema9_fixture(&database, &state);
    let control = directory.path().join(format!(
        "host-control-{:x}.json",
        Sha256::digest(b"browser")
    ));
    let before = br#"{"epoch":7,"human":true,"pauseReads":true,"awaitingObservation":false,"actor":"operator","reason":"paused","flights":{},"audit":[]}"#;
    fs::write(&control, before).unwrap();

    let result = runtime_migration::migrate(
        &database,
        || Ok(()),
        |stage| {
            if stage == runtime_migration::MigrationStage::BackupVerified {
                let lock = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(control.with_extension("lock"))
                    .unwrap();
                assert!(matches!(
                    lock.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
                // Simulate a caller that disregards the cooperative lock.
                fs::write(&control, b"changed").unwrap();
            }
            Ok(())
        },
    );
    assert_eq!(
        result.unwrap_err(),
        "browser_runtime_migration_control_source_changed"
    );
    assert_schema9_unchanged(&original, &serde_json::to_string(&state).unwrap());
}

#[test]
fn runtime_host_migration_process_exit_preserves_v9_at_every_precommit_stage() {
    let exe = std::env::current_exe().unwrap();
    for stage in [
        runtime_migration::MigrationStage::BackupVerified,
        runtime_migration::MigrationStage::RecordsWritten,
        runtime_migration::MigrationStage::BeforeCommit,
    ] {
        let directory = TempDirectory::new();
        let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
        let state = BrowserSessionState {
            next_session_sequence: 23,
            ..Default::default()
        };
        let original = schema9_fixture(&database, &state);
        let result = std::process::Command::new(&exe)
            .arg("runtime_host_migration_exit_fixture_entry")
            .env("AGENT_BROWSER_P320_TEST_DATABASE", &database)
            .env("AGENT_BROWSER_P320_TEST_EXIT_AT", format!("{stage:?}"))
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(79),
            "fixture did not terminate at {stage:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_schema9_unchanged(&original, &serde_json::to_string(&state).unwrap());
        runtime_migration::migrate_existing(&database).unwrap();
        assert_eq!(
            BrowserSessionSqliteStore::open_read_only(&database)
                .unwrap()
                .load_session_state()
                .unwrap(),
            state
        );
    }
}

#[test]
fn runtime_host_migration_exit_fixture_entry() {
    let Some(database) = std::env::var_os("AGENT_BROWSER_P320_TEST_DATABASE") else {
        return;
    };
    let stop = std::env::var("AGENT_BROWSER_P320_TEST_EXIT_AT").unwrap();
    runtime_migration::migrate(
        Path::new(&database),
        || Ok(()),
        |stage| {
            if format!("{stage:?}") == stop {
                std::process::exit(79);
            }
            Ok(())
        },
    )
    .unwrap();
    panic!("did not reach the requested migration stage");
}

#[test]
fn runtime_host_migration_preserves_v9_replay_fences_and_indexes_new_receipts() {
    let directory = TempDirectory::new();
    let database = directory.path().join(BROWSER_RUNTIME_DATABASE_FILENAME);
    let legacy = schema9_fixture(&database, &BrowserSessionState::default());
    // The v9 insert trigger updates counters. It does not know the v10 queue.
    legacy.execute_batch(
        "CREATE TABLE task_receipt_clock(
            id INTEGER PRIMARY KEY, current INTEGER NOT NULL, retired INTEGER NOT NULL,
            latest_tick_ms INTEGER NOT NULL, observed_lower_ms INTEGER NOT NULL);
         INSERT INTO task_receipt_clock VALUES(1,2,1,0,0);
         CREATE TABLE task_receipt_counts(
            id INTEGER PRIMARY KEY, rows INTEGER NOT NULL, identifier_bytes INTEGER NOT NULL,
            legacy_markers INTEGER NOT NULL, held INTEGER NOT NULL, reclaimed INTEGER NOT NULL);
         INSERT INTO task_receipt_counts VALUES(1,0,0,0,0,0);
         CREATE TABLE task_receipt_epochs(generation INTEGER PRIMARY KEY, closed_upper_ms INTEGER);
         CREATE TABLE task_receipt_versioned_tasks(task_id TEXT PRIMARY KEY);
         CREATE TABLE task_receipt_lifetimes(
            task_id TEXT NOT NULL, request_id TEXT NOT NULL, issued INTEGER, ended INTEGER,
            window_ms INTEGER NOT NULL, exhausted INTEGER NOT NULL, needs_investigation INTEGER NOT NULL,
            native_input INTEGER NOT NULL, observation_id TEXT, held INTEGER NOT NULL DEFAULT 0,
            expired INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(task_id,request_id));
         CREATE TRIGGER task_receipt_add AFTER INSERT ON task_receipt_lifetimes BEGIN
            UPDATE task_receipt_counts SET rows=rows+1 WHERE id=1;
         END;
         INSERT INTO task_receipt_lifetimes VALUES(
            'task','r1~1~5cf45478-9c09-4df4-8f5e-56c74e984154',1,1,
            604800000,0,0,0,NULL,0,1);",
    ).unwrap();
    runtime_migration::migrate_existing(&database).unwrap();

    let mut current = BrowserSessionSqliteStore::open(directory.path()).unwrap();
    let expired = current
        .recorded_task_operation("task", "r1~1~5cf45478-9c09-4df4-8f5e-56c74e984154")
        .unwrap_err();
    assert!(expired.starts_with("browser_task_operation_expired:"));

    let mut operation = BrowserTaskOperation {
        request_id: "r1~2~f52c6b02-255a-42a2-93f9-7c2dfa8f9d97".into(),
        task_id: "task".into(),
        profile_id: "profile".into(),
        browser_id: "browser".into(),
        tab_id: "tab".into(),
        target_id: "target".into(),
        process_pid: 12345,
        process_identity: None,
        control_epoch: 7,
        action: "click".into(),
        fingerprint: "synthetic-fingerprint".into(),
        state: BrowserTaskOperationState::Pending,
        created_at_ms: 100,
        completed_at_ms: None,
        evidence_references: BTreeMap::new(),
    };
    for (state, completed_at) in [
        (BrowserTaskOperationState::Pending, None),
        (BrowserTaskOperationState::OwnerAcknowledged, Some(110)),
    ] {
        operation.state = state;
        operation.completed_at_ms = completed_at;
        current
            .write_rows(|db| {
                task_store::put_action(db, &operation)?;
                crate::native::browser_task_operation_retention::record(db, &operation)?;
                Ok(true)
            })
            .unwrap();
        let waiting: i64 = current
            .connection
            .query_row("SELECT count(*) FROM task_receipt_dirty", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(waiting, 0, "indexed {state:?} receipt still queued");
    }
    assert_eq!(
        current
            .recorded_task_operation("task", &operation.request_id)
            .unwrap(),
        Some(operation)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn runtime_host_migration_startup_refuses_live_predecessor_and_enables_reconnect_gate() {
    let directory = TempDirectory::new();
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
    ]);
    guard.set("HOME", directory.path().to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    guard.set(
        "AGENT_BROWSER_RUNTIME_HOST_INGRESS_STATE",
        directory.path().join("ingress.json").to_str().unwrap(),
    );
    let database = BrowserSessionSqliteStore::default_sqlite_path().unwrap();
    let service = database.parent().unwrap();
    fs::create_dir_all(service).unwrap();
    drop(schema9_fixture(&database, &BrowserSessionState::default()));
    assert_eq!(
        BrowserSessionSqliteStore::default_sqlite().err().as_deref(),
        Some("browser_runtime_migration_required:9")
    );

    let sockets = directory.path().join("s");
    fs::create_dir(&sockets).unwrap();
    let pid_file = sockets.join("runtime-host.pid");
    fs::write(&pid_file, std::process::id().to_string()).unwrap();
    let refused = runtime_migration::prepare_host_startup(&sockets).unwrap_err();
    assert!(refused.starts_with("browser_runtime_migration_previous_host_live:"));
    assert!(!service.join(BROWSER_RUNTIME_BACKUP_DIRECTORY).exists());

    fs::remove_file(pid_file).unwrap();
    assert!(runtime_migration::prepare_host_startup(&sockets).unwrap());
    assert!(runtime_migration::prepare_host_startup(&sockets).unwrap());
    assert!(BrowserSessionSqliteStore::open_read_only(&database).is_ok());
}
