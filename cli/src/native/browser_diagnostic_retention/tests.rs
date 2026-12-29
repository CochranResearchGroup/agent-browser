use super::*;
use crate::native::browser_session_store::session_records;
use serde_json::json;

const DAY: u64 = 86_400_000;

fn clock(day: u64) -> ServiceTimeOrigin {
    ServiceTimeOrigin::new("fixture".into(), day * DAY, day * DAY + 1).unwrap()
}

fn fixture(doc: Value) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE runtime_metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE state_documents(kind TEXT PRIMARY KEY, schema_version TEXT, json TEXT NOT NULL);
         CREATE TABLE terminal_history_archive(sequence INTEGER PRIMARY KEY, kind TEXT NOT NULL,digest TEXT NOT NULL,json TEXT NOT NULL,UNIQUE(kind,digest));",
    ).unwrap();
    session_records::install(&db).unwrap();
    store(&db, doc);
    db
}

fn store(db: &Connection, state: Value) {
    session_records::save(db, "fixture", state).unwrap();
}

fn doc(db: &Connection) -> Value {
    session_records::load(db).unwrap().unwrap().1
}

fn archive(db: &Connection, id: &str, ended: u64) {
    db.execute(
        "INSERT INTO terminal_history_archive(kind,digest,json) VALUES ('sessionHistory',?1,?2)",
        params![id, json!({"id":id, "endedAtMs":ended}).to_string()],
    )
    .unwrap();
}

fn until_idle(db: &mut Connection, now: &ServiceTimeOrigin) {
    for _ in 0..20 {
        if !run_batch(db, now).unwrap() {
            return;
        }
    }
    panic!("bounded batches failed to drain");
}

#[test]
fn expiry_and_shared_budget_cover_active_and_archived_diagnostics() {
    let mut db = fixture(json!({
        "navigationHistory": [{"url":"old","visitedAtMs":10*DAY},{"url":"recent","visitedAtMs":39*DAY}],
        "navigationDailySummaries": [{"lastVisitedAtMs":5*DAY}],
        "sessionHistory":[{"id":"ended","endedAtMs":3*DAY}],
        "tabHistory":[{"id":"recent-tab","closedAtMs":16*DAY}],
        "taskOperations":{"task":{"operation":{"state":"uncertain"}}},
        "sessions":{"keep-live":{"id":"keep-live"}}
    }));
    archive(&db, "old-archive", 5 * DAY);
    archive(&db, "archive-under-age", 15 * DAY);
    until_idle(&mut db, &clock(40));
    let state = doc(&db);
    assert_eq!(
        state["navigationHistory"],
        json!([{"url":"recent","visitedAtMs":39*DAY}])
    );
    assert_eq!(state["navigationDailySummaries"], json!([]));
    assert_eq!(state["sessionHistory"], json!([]));
    assert_eq!(
        state["taskOperations"]["task"]["operation"]["state"],
        "uncertain"
    );
    assert_eq!(state["sessions"]["keep-live"]["id"], "keep-live");
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM terminal_history_archive", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        1
    );
    let receipt = status(&db).unwrap()["lastBatch"].clone();
    assert_eq!(receipt["removedByAge"]["records"], 4);
    assert_eq!(receipt["removedForBudget"]["records"], 0);
    let remaining = receipt["remaining"]["logicalBytes"].as_u64().unwrap();
    set_policy(&mut db, &json!({"maximumBytes":remaining-1}).to_string()).unwrap();
    until_idle(&mut db, &clock(40));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM terminal_history_archive", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        0,
        "the oldest eligible row spans the archive boundary"
    );
    assert_eq!(doc(&db)["tabHistory"], state["tabHistory"]);
    assert_eq!(
        status(&db).unwrap()["lastBatch"]["removedForBudget"]["records"],
        1
    );
}

#[test]
fn a_live_target_keeps_its_latest_navigation_at_zero_budget() {
    let mut db = fixture(
        json!({"tabs":{"tab":{"id":"tab","sessionId":"s","browserId":"b"}},
        "navigationHistory":[{"tabId":"tab","sessionId":"s","browserId":"b","url":"old","visitedAtMs":DAY},
                             {"tabId":"tab","sessionId":"s","browserId":"b","url":"current","visitedAtMs":2*DAY}]}),
    );
    set_policy(&mut db, r#"{"maximumBytes":0}"#).unwrap();
    until_idle(&mut db, &clock(40));
    assert_eq!(doc(&db)["navigationHistory"].as_array().unwrap().len(), 1);
    assert_eq!(doc(&db)["navigationHistory"][0]["url"], "current");
    let receipt = &status(&db).unwrap()["lastBatch"];
    assert_eq!(receipt["protected"]["liveTabRecovery"]["records"], 1);
    assert!(receipt["overBudgetBytes"].as_u64().unwrap() > 0);
    assert!(!receipt.to_string().contains("current"));
}

#[test]
fn automatic_pass_deletes_at_most_one_batch_and_retries_without_replay() {
    let mut db = fixture(
        json!({"tabHistory":(0..(MAX_BATCH*2+7)).map(|i|json!({"id":i.to_string(),"closedAtMs":DAY})).collect::<Vec<_>>()}),
    );
    assert!(run_batch(&mut db, &clock(35)).unwrap());
    assert_eq!(
        doc(&db)["tabHistory"].as_array().unwrap().len(),
        MAX_BATCH + 7
    );
    assert!(run_batch(&mut db, &clock(35)).unwrap());
    assert!(!run_batch(&mut db, &clock(35)).unwrap());
    assert_eq!(doc(&db)["tabHistory"], json!([]));
    assert!(!run_batch(&mut db, &clock(35)).unwrap());
    assert_eq!(
        status(&db).unwrap()["lastBatch"]["removedByAge"]["records"],
        0
    );
}

#[test]
fn qualified_expiry_releases_history_while_valid_links_preserve_reconnect_evidence() {
    let now = clock(50);
    let mut expired = json!({"id":"gone","sessionId":"s-gone","tabId":"t-gone"});
    expired["expiresAtMs"] = json!(2 * DAY);
    expired["retentionTime"] = json!({"origin":clock(1),"lifetimeMs":DAY});
    let active = json!({"id":"keep","sessionId":"s-keep","tabId":"t-keep"});
    let indeterminate =
        json!({"id":"legacy","sessionId":"s-legacy","tabId":"t-legacy","expiresAtMs":123});
    let mut db = fixture(json!({
        "remoteViewTabHandoffs":{"gone":expired,"keep":active,"legacy":indeterminate},
        "sessionHistory":[{"id":"s-gone","endedAtMs":DAY},{"id":"s-keep","endedAtMs":DAY},{"id":"s-legacy","endedAtMs":DAY}],
        "tabHistory":[{"id":"t-gone","closedAtMs":DAY},{"id":"t-keep","closedAtMs":DAY}],
        "navigationHistory":[{"tabId":"t-keep","url":"old","visitedAtMs":DAY},{"tabId":"t-keep","url":"needed","visitedAtMs":2*DAY},
        {"tabId":"t-gone","url":"gone","visitedAtMs":2*DAY}]
    }));
    archive(&db, "s-gone", DAY);
    archive(&db, "s-legacy", DAY);
    set_policy(&mut db, r#"{"maximumBytes":0}"#).unwrap();
    until_idle(&mut db, &now);
    let next = doc(&db);
    assert_eq!(
        next["navigationHistory"],
        json!([{"tabId":"t-keep","url":"needed","visitedAtMs":2*DAY}])
    );
    assert_eq!(next["sessionHistory"].as_array().unwrap().len(), 2);
    assert_eq!(
        next["tabHistory"],
        json!([{"id":"t-keep","closedAtMs":DAY}])
    );
    assert_eq!(
        db.query_row("SELECT digest FROM terminal_history_archive", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "s-legacy"
    );
    let r = status(&db).unwrap();
    assert_eq!(
        r["lastBatch"]["separateObligations"]["expiredHandoffs"]["records"],
        1
    );
    assert!(r["lastBatch"]["protectedOverBudgetBytes"].as_u64().unwrap() > 0);
}

#[test]
fn undated_diagnostics_get_one_grace_period_even_under_pressure() {
    let mut db = fixture(json!({"tabHistory":[{"id":"unknown","closedAtMs":0}]}));
    archive(&db, "old-undated", 0);
    set_policy(&mut db, r#"{"maximumBytes":0,"summaryDays":4}"#).unwrap();
    until_idle(&mut db, &clock(50));
    assert_eq!(
        status(&db).unwrap()["lastBatch"]["protected"]["undatedGrace"]["records"],
        2
    );
    until_idle(&mut db, &clock(53));
    assert_eq!(doc(&db)["tabHistory"].as_array().unwrap().len(), 1);
    until_idle(&mut db, &clock(55));
    assert_eq!(doc(&db)["tabHistory"], json!([]));
    assert_eq!(
        status(&db).unwrap()["lastBatch"]["removedByAge"]["records"],
        2
    );
}

#[test]
fn legacy_archive_backfill_is_bounded_and_tracks_concurrent_publications() {
    let mut db = fixture(json!({}));
    for i in 0..(MAX_BATCH + 6) {
        archive(&db, &format!("legacy-{i}"), DAY);
    }
    assert!(run_batch(&mut db, &clock(40)).unwrap());
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM diagnostic_archive_rows", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        MAX_BATCH as i64
    );
    archive(&db, "fresh", 40 * DAY);
    db.execute(
        "DELETE FROM terminal_history_archive WHERE digest='legacy-1'",
        [],
    )
    .unwrap();
    until_idle(&mut db, &clock(40));
    assert_eq!(
        db.query_row("SELECT digest FROM terminal_history_archive", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "fresh"
    );
    assert_eq!(
        db.query_row("SELECT records FROM diagnostic_archive_totals", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        1
    );
}

#[test]
fn pressure_is_one_byte_budget_and_each_sweep_preserves_policy_updates() {
    let mut db = fixture(json!({"tabHistory":[{"id":"tab","closedAtMs":2*DAY}],
        "sessionHistory":[{"id":"session","endedAtMs":4*DAY}],
        "navigationHistory":[{"tabId":"a","visitedAtMs":3*DAY,"url":"recent"}]}));
    archive(&db, "archive", DAY);
    set_policy(&mut db, r#"{"summaryDays":40}"#).unwrap();
    until_idle(&mut db, &clock(5));
    let total = status(&db).unwrap()["lastBatch"]["remaining"]["logicalBytes"]
        .as_u64()
        .unwrap();
    let bytes = db
        .query_row(
            "SELECT logical_bytes FROM diagnostic_archive_rows",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    set_policy(
        &mut db,
        &json!({"maximumBytes":total-(bytes as u64)-1}).to_string(),
    )
    .unwrap();
    until_idle(&mut db, &clock(5));
    let remaining = doc(&db);
    assert_eq!(remaining["tabHistory"], json!([]));
    assert_eq!(remaining["navigationHistory"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["sessionHistory"].as_array().unwrap().len(), 1);
    let record = status(&db).unwrap();
    assert_eq!(record["policy"]["summaryDays"], 40);
    assert_eq!(record["lastBatch"]["overBudgetBytes"], 0);
    assert_eq!(record["lastReclamation"]["removedForBudget"]["records"], 2);
    assert!(set_policy(&mut db, r#"{"summaryDays":-1,"maximumBytes":0}"#).is_err());
    assert_eq!(status(&db).unwrap()["policy"], record["policy"]);
    until_idle(&mut db, &clock(5));
    assert_eq!(
        status(&db).unwrap()["lastReclamation"],
        record["lastReclamation"]
    );
}

#[test]
fn foreground_writer_keeps_its_uncommitted_changes_and_cleanup_retries() {
    let path = std::env::temp_dir().join(format!(
        "ab-diagnostic-retention-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    let mut foreground = Connection::open(&path).unwrap();
    foreground
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    foreground.execute_batch(
        "CREATE TABLE runtime_metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE state_documents(kind TEXT PRIMARY KEY, schema_version TEXT,json TEXT NOT NULL);"
    ).unwrap();
    session_records::install(&foreground).unwrap();
    store(&foreground, json!({}));
    until_idle(&mut foreground, &clock(35));
    let mut background = Connection::open(&path).unwrap();
    background.busy_timeout(std::time::Duration::ZERO).unwrap();
    let tx = foreground
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    store(
        &tx,
        json!({"sessions":{"live":{"id":"live"}},"tabHistory":[{"id":"old","closedAtMs":DAY}]}),
    );
    assert_eq!(
        run_batch(&mut background, &clock(35)).unwrap_err(),
        "diagnostic_retention_yielded_to_writer"
    );
    tx.commit().unwrap();
    until_idle(&mut background, &clock(35));
    assert_eq!(doc(&foreground)["sessions"], json!({"live":{"id":"live"}}));
    assert_eq!(doc(&foreground)["tabHistory"], json!([]));
    drop(background);
    drop(foreground);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn steady_publication_stays_within_the_shared_budget_across_sixty_days() {
    let mut db = fixture(json!({"navigationHistory":[],"tabHistory":[]}));
    set_policy(&mut db, r#"{"maximumBytes":2048}"#).unwrap();
    for day in 1..=60 {
        let mut state = doc(&db);
        for visit in 0..12 {
            state["navigationHistory"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "url":format!("https://example.test/{day}/{visit}"),"visitedAtMs":day*DAY
                }));
        }
        state["tabHistory"].as_array_mut().unwrap().push(json!({
            "id":format!("tab-{day}"),"closedAtMs":day*DAY
        }));
        store(&db, state);
        archive(&db, &format!("session-{day}"), day * DAY);
        until_idle(&mut db, &clock(day));
        let report = status(&db).unwrap();
        assert!(
            report["lastBatch"]["remaining"]["logicalBytes"]
                .as_u64()
                .unwrap()
                <= 2048
        );
        assert!(doc(&db)["navigationHistory"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| record["visitedAtMs"].as_u64().unwrap() + 7 * DAY > day * DAY));
    }
}

#[test]
fn successive_diagnostic_batches_classify_once_and_idle_ticks_read_no_history_payload() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let mut cache = None;
    let rows = (0..384)
        .map(|i| json!({"url":i.to_string(),"visitedAtMs":DAY}))
        .collect::<Vec<_>>();
    let mut db = fixture(json!({"navigationHistory":rows}));
    db.execute_batch("CREATE TABLE task_operation_archive(task_id TEXT,request_id TEXT,json TEXT);INSERT INTO task_operation_archive VALUES('t','x','{}');").unwrap();
    assert!(run_batch_cached(&mut db, &clock(40), &mut cache).unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let archived = Arc::new(AtomicUsize::new(0));
    let aggregate_reads = reads.clone();
    let archived_reads = archived.clone();
    db.authorizer(Some(move |ctx: AuthContext<'_>| {
        match ctx.action {
            AuthAction::Read {
                table_name: "state_documents",
                column_name: "json",
            } => {
                aggregate_reads.fetch_add(1, Ordering::Relaxed);
            }
            AuthAction::Read {
                table_name: "task_operation_archive",
                column_name: "json",
            } => {
                archived_reads.fetch_add(1, Ordering::Relaxed);
            }
            _ => (),
        }
        Authorization::Allow
    }))
    .unwrap();
    assert!(run_batch_cached(&mut db, &clock(40), &mut cache).unwrap());
    assert!(!run_batch_cached(&mut db, &clock(40), &mut cache).unwrap());
    assert_eq!(
        archived.load(Ordering::Relaxed),
        0,
        "background passes read unrelated archived original payloads"
    );
    let before_idle = reads.load(Ordering::Relaxed);
    assert!(!run_batch_cached(&mut db, &clock(41), &mut cache).unwrap());
    assert_eq!(
        reads.load(Ordering::Relaxed),
        before_idle,
        "idle tick reopened historical payload"
    );
}

#[test]
fn idle_cache_wakes_for_age_and_reclassifies_foreground_history_before_deleting() {
    let mut db = fixture(json!({"navigationHistory":[{"url":"old","visitedAtMs":10*DAY}]}));
    set_policy(&mut db, r#"{"navigationDays":7,"summaryDays":7}"#).unwrap();
    let mut cache = None;
    assert!(!run_batch_cached(&mut db, &clock(14), &mut cache).unwrap());
    assert_eq!(doc(&db)["navigationHistory"].as_array().unwrap().len(), 1);

    // The foreground writer puts a different row at the old ordinal and moves
    // the original to ordinal one while the background worker is idle.
    let newer = json!({"url":"new","visitedAtMs":16*DAY});
    session_records::save(
        &db,
        "fixture",
        json!({"navigationHistory":[newer,{"url":"old","visitedAtMs":10*DAY}]}),
    )
    .unwrap();
    assert!(!run_batch_cached(&mut db, &clock(16), &mut cache).unwrap());
    assert_eq!(doc(&db)["navigationHistory"].as_array().unwrap().len(), 2);
    assert!(!run_batch_cached(&mut db, &clock(17), &mut cache).unwrap());
    assert_eq!(doc(&db)["navigationHistory"], json!([newer]));

    archive(&db, "concurrent", DAY);
    assert!(!run_batch_cached(&mut db, &clock(40), &mut cache).unwrap());
    assert_eq!(doc(&db)["navigationHistory"], json!([]));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM terminal_history_archive", [], |r| r
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
}

#[test]
fn pending_archive_work_survives_an_independent_receipt_failure() {
    use crate::connection::stable_time::{fixture_stamp, Fixture};
    use crate::test_utils::EnvGuard;

    let home = std::env::temp_dir().join(format!("maintenance-pending-{}", uuid::Uuid::new_v4()));
    let guard = EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    guard.set("HOME", home.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", home.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let _clock = Fixture::set(Ok(fixture_stamp(1800000000000)));
    let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    store.save_session_state(&Default::default()).unwrap();
    let db = store.remote_view_mutation_connection();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS terminal_history_archive (
         sequence INTEGER PRIMARY KEY,kind TEXT NOT NULL,digest TEXT NOT NULL,json TEXT NOT NULL,
         UNIQUE(kind,digest));",
    )
    .unwrap();
    for n in 0..300 {
        archive(db, &format!("ended-{n}"), 1);
    }
    // An unrelated failed legacy receipt import must remain observable while
    // already committed diagnostic work continues on the backlog cadence.
    db.execute_batch("CREATE TABLE task_receipt_clock(fault_injected INTEGER)")
        .unwrap();
    assert!(owner_pass().unwrap());
    assert_eq!(
        metadata(db, "diagnostic_retention_archive_backfill")
            .unwrap()
            .as_deref(),
        Some("[128,300]")
    );
    assert_eq!(
        metadata(db, LAST_ERROR).unwrap().as_deref(),
        Some("browser_task_operation_retention_store_unavailable")
    );
    db.execute_batch("DROP TABLE task_receipt_clock").unwrap();
    assert!(owner_pass().unwrap());
    assert_eq!(
        metadata(db, "diagnostic_retention_archive_backfill")
            .unwrap()
            .as_deref(),
        Some("[256,300]")
    );
    drop(store);
    crate::test_utils::remove_owned_fixture_dir(&home).unwrap();
}

#[test]
fn tab_activity_preserves_history_classification_but_reassignment_invalidates_it() {
    let db = fixture(json!({"tabs":{"t":{"id":"t","sessionId":"s","browserId":"b"}}}));
    let before = active::revision(&db).unwrap();
    let update = |session: &str, browser: &str| {
        let tab = json!({"id":"t","sessionId":session,"browserId":browser,"lastActivityAtMs":42});
        session_records::put_record(&db, "tabs", "t", &tab).unwrap();
        active::revision(&db).unwrap()
    };
    assert_eq!(update("s", "b"), before);
    let moved = update("other", "b");
    assert_ne!(moved, before);
    assert_ne!(update("other", "new"), moved);
}

#[test]
fn retention_classification_uses_history_metadata_without_payloads() {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let db = fixture(
        json!({"navigationHistory":[{"visitedAtMs":DAY,"url":"https://example.invalid/retained"}],"remoteViewTabHandoffs":{"link":{"id":"link","tabId":"t","sessionId":"s"}}}),
    );
    let revision = active::revision(&db).unwrap();
    db.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Read {
            table_name: "session_history_rows" | "session_records",
            column_name: "json",
        } => Authorization::Deny,
        _ => Authorization::Allow,
    }))
    .unwrap();
    active::Active::load(&db, revision, &clock(3)).unwrap();
}

#[test]
fn cold_retention_reads_history_metadata_without_seeking_each_payload() {
    let rows: Vec<_> = (0..512)
        .map(|i| json!({"visitedAtMs":DAY+i, "url": "x".repeat(1024)}))
        .collect();
    let db = fixture(json!({"navigationHistory": rows}));
    let revision = active::revision(&db).unwrap();
    fn counter(db: &Connection, metric: i32) -> i32 {
        let (mut value, mut high) = (0, 0);
        // SAFETY: the live connection and both counters outlive the synchronous call.
        let rc = unsafe {
            rusqlite::ffi::sqlite3_db_status(
                db.handle(),
                metric,
                &mut value,
                &mut high,
                0,
            )
        };
        assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
        value
    }
    // Count pager lookups, including uncached pages. This measures SQLite
    // work, not physical I/O (direct overflow reads can bypass the cache).
    let page_accesses = || {
        counter(&db, rusqlite::ffi::SQLITE_DBSTATUS_CACHE_HIT)
            + counter(&db, rusqlite::ffi::SQLITE_DBSTATUS_CACHE_MISS)
    };
    let start = page_accesses();
    active::Active::load(&db, revision, &clock(3)).unwrap();
    let pages = page_accesses() - start;
    // An index scan should visit fewer pages than there are history entries.
    assert!(
        pages < 512,
        "512 history entries required {pages} page visits"
    );
}

#[test]
fn retention_index_keeps_only_the_pins_and_timestamp_needed_by_each_kind() {
    let db = fixture(json!({}));
    let payload = json!({
        "id": "summary", "tabId": "tab", "browserId": "browser", "sessionId": "session",
        "visitedAtMs": 1, "lastVisitedAtMs": 2, "endedAtMs": 3, "closedAtMs": 4,
        "url": "https://example.invalid/é"
    })
    .to_string();
    for (kind, mut expected) in [
        ("sessionHistory", json!({"id":"summary","endedAtMs":3})),
        ("tabHistory", json!({"id":"summary","closedAtMs":4})),
        ("navigationDailySummaries", json!({"lastVisitedAtMs":2})),
        (
            "navigationHistory",
            json!({"tabId":"tab","browserId":"browser","sessionId":"session","visitedAtMs":1}),
        ),
    ] {
        db.execute(
            "INSERT INTO session_history_rows(collection,owner,ordinal,json) VALUES(?1,'',7,?2)",
            params![kind, payload],
        )
        .unwrap();
        let facts: String = db
            .query_row(
                "SELECT facts FROM session_history_rows WHERE collection=?1",
                [kind],
                |row| row.get(0),
            )
            .unwrap();
        expected["ordinal"] = json!(7);
        expected["bytes"] = json!(payload.len());
        assert_eq!(
            serde_json::from_str::<Value>(&facts).unwrap(),
            expected,
            "{kind}"
        );
    }
}
