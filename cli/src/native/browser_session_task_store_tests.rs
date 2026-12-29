use super::*;
use serde_json::{json, Map, Value};

fn connection() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize_runtime_schema(&db).unwrap();
    db
}

/// Every live field populated, so a field missing from `apply_row` fails here.
fn populated() -> Value {
    let mut value = serde_json::to_value(BrowserSessionState::default()).unwrap();
    let session = |id: &str, browser: &str| json!({"id":id,"name":format!("name-{id}"),"profileId":"p","browserId":browser,"createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":2,"currentTabId":format!("tab-{id}")});
    let tab = |id: &str, browser: &str| json!({"id":format!("tab-{id}"),"targetId":format!("target-{id}"),"browserId":browser,"sessionId":id,"createdAtMs":1,"lastActivityAtMs":1});
    let browser = |id: &str, sessions: &[&str]| json!({"id":id,"profileId":"p","pid":7,"cdpEndpoint":"","desktop":null,"activeSessionIds":sessions});
    value["sessions"] =
        json!({"a":session("a","one"),"b":session("b","one"),"c":session("c","two")});
    value["tabs"] = json!({"tab-a":tab("a","one"),"tab-b":tab("b","one"),"tab-c":tab("c","two")});
    value["browsers"] = json!({"one":browser("one",&["a","b"]),"two":browser("two",&["c"])});
    value["sharedBrowserIds"] = json!(["one", "two"]);
    value["idleClosedBrowsers"] = json!({"old":3});
    value["profileOperationIds"] = json!({"p":"operation"});
    value["profileExecutables"] = json!({"p":"/chrome"});
    value["attachedTaskTargets"] = json!({"a":"target-a"});
    value["leaveOpenSessionIds"] = json!(["a"]);
    value["normalExpiryTabIds"] = json!(["tab-a"]);
    value["nextSessionSequence"] = json!(9);
    value["tabLifetimePolicySources"] = json!({"link":"task"});
    value
}

fn state(value: Value) -> BrowserSessionState {
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_reader_follows_changed_and_removed_rows_without_a_full_read() {
    let store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    let mut expected = populated();
    store.save_session_state(&state(expected.clone())).unwrap();
    let mut held = store.load_session_state().unwrap();
    let cursor = store.change_cursor().unwrap();
    assert!(store
        .changes_since(cursor)
        .unwrap()
        .unwrap()
        .rows
        .is_empty());

    expected["sessions"]["a"]["lastActivityAtMs"] = json!(5);
    expected["sessions"].as_object_mut().unwrap().remove("c");
    expected["tabs"].as_object_mut().unwrap().remove("tab-c");
    expected["leaveOpenSessionIds"] = json!([]);
    expected["nextSessionSequence"] = json!(10);
    expected["hostPolicies"]["revision"] = json!(4);
    expected["idleClosedBrowsers"] = json!({});
    store.save_session_state(&state(expected)).unwrap();
    let reads = super::super::session_snapshot_read_count();
    let changes = store.changes_since(cursor).unwrap().unwrap();
    assert!(changes.apply(&mut held).unwrap());
    assert_eq!(super::super::session_snapshot_read_count(), reads);
    assert_eq!(held, store.load_session_state().unwrap());
    assert!(
        changes.apply(&mut held).unwrap(),
        "applying twice is harmless"
    );
    assert_eq!(held, store.load_session_state().unwrap());
}

#[test]
fn every_live_collection_can_be_applied_from_its_rows() {
    let source = connection();
    save_document(
        &source,
        SESSION_STATE_DOCUMENT,
        BROWSER_SESSION_STATE_SCHEMA_V1,
        &state(populated()),
    )
    .unwrap();
    // Field names come from the model, so a new one must be handled here.
    let empty = serde_json::to_string(&BrowserSessionState::default()).unwrap();
    let names: BTreeSet<String> = serde_json::from_str::<Map<String, Value>>(&empty)
        .unwrap()
        .into_iter()
        .chain(
            serde_json::to_value(state(populated()))
                .unwrap()
                .as_object()
                .unwrap()
                .clone(),
        )
        .map(|(name, _)| name)
        .collect();
    let mut probe = BrowserSessionState::default();
    for name in names {
        if session_records::is_history(&name) || name == "hostPolicies" || name == "taskOperations"
        {
            continue;
        }
        let as_map = (name.clone(), String::new(), "absent".to_owned());
        let as_field = ("field".to_owned(), String::new(), name.clone());
        assert!(
            apply_row(&mut probe, &as_map, None).unwrap()
                || apply_row(&mut probe, &as_field, None).unwrap(),
            "{name} is not applied from its rows"
        );
    }
}

#[test]
fn warm_reader_tracks_history_until_the_log_is_pruned() {
    let store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    let mut value = populated();
    store.save_session_state(&state(value.clone())).unwrap();
    let cursor = store.change_cursor().unwrap();
    value["sessionHistory"] = json!([{"id":"old","name":"old","profileId":"p","browserId":"x","createdAtMs":1,"lastActivityAtMs":1,"endedAtMs":2,"reason":"explicit_close"}]);
    let mut held = store.load_session_state().unwrap();
    store.save_session_state(&state(value)).unwrap();
    let changes = store.changes_since(cursor).unwrap().expect("history delta");
    for _ in 0..2 {
        assert!(changes.apply(&mut held).unwrap());
        assert_eq!(held, store.load_session_state().unwrap());
    }
    let cursor = store.change_cursor().unwrap();
    store
        .connection
        .execute(
            "DELETE FROM session_history_rows WHERE collection='sessionHistory'",
            [],
        )
        .unwrap();
    let changes = store
        .changes_since(cursor)
        .unwrap()
        .expect("retention delta");
    assert!(changes.apply(&mut held).unwrap());
    assert_eq!(held, store.load_session_state().unwrap());

    let cursor = store.change_cursor().unwrap();
    for _ in 0..6000 {
        session_records::put(&store.connection, "idleClosedBrowsers", "", "old", "4").unwrap();
    }
    assert!(
        store.changes_since(cursor).unwrap().is_none(),
        "log was pruned"
    );
    let kept: i64 = store
        .connection
        .query_row("SELECT count(*) FROM session_changes", [], |row| row.get(0))
        .unwrap();
    assert!((4096..=5120).contains(&kept), "{kept}");
}

#[test]
fn headless_dispatch_without_bindings_reads_only_the_requested_session() {
    let store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    store.save_session_state(&state(populated())).unwrap();
    // A binding on a different browser must not bring the target's peers into scope.
    session_records::put(&store.connection, "hostBindings", "", "c", "{}").unwrap();
    let scope = store.load_task_scope("a").unwrap();
    let scope = scope.view();
    assert_eq!(scope.sessions.keys().collect::<Vec<_>>(), ["a"]);
    assert!(scope.tabs.is_empty());
    assert_eq!(scope.browsers.keys().collect::<Vec<_>>(), ["one"]);
    assert!(scope.shared_browser_ids.contains("one"));
    assert_eq!(scope.profile_operation_ids["p"], "operation");
    assert!(store
        .load_task_scope("gone")
        .unwrap()
        .view()
        .sessions
        .is_empty());
}

#[test]
fn a_small_save_yields_to_a_changed_row_or_an_unfinished_retirement() {
    let mut store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    store.save_session_state(&state(populated())).unwrap();
    let edit = |expected: u64, next: u64| {
        let row = |value: u64| value.to_string();
        [RowEdit {
            collection: "idleClosedBrowsers",
            key: "old".into(),
            expected: Some(row(expected)),
            next: row(next),
        }]
    };
    assert!(store.publish_rows(&edit(3, 4)).unwrap());
    assert!(
        !store.publish_rows(&edit(3, 5)).unwrap(),
        "stale expectation"
    );
    let ledger = |records: Value| {
        store_ledger(&store.connection, &json!({"records":records}));
    };
    ledger(json!({"r":{"deferred":false,"completed":null}}));
    let open = |db: &Connection| -> i64 {
        db.query_row("SELECT count(*) FROM open_retirements", [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(open(&store.connection), 1);
    assert!(!store.publish_rows(&edit(4, 5)).unwrap(), "retirement open");
    store_ledger(
        &store.connection,
        &json!({"records":{"r":{"deferred":false,"completed":{}},"s":{"deferred":true}}}),
    );
    assert_eq!(open(&store.connection), 0);
    assert!(store.publish_rows(&edit(4, 5)).unwrap());
}

fn store_ledger(db: &Connection, ledger: &Value) {
    save_document(db, "browser_idle_retirement_custody", "v1", ledger).unwrap();
}

#[test]
fn mode_inspection_needs_only_the_addressed_task_and_browser() {
    let store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    store.save_session_state(&state(populated())).unwrap();
    store
        .inspect_task_mode_with("a", |scope, browser| {
            assert_eq!(browser.id, "one");
            assert_eq!(scope.sessions.keys().collect::<Vec<_>>(), ["a"]);
            assert_eq!(scope.tabs.keys().collect::<Vec<_>>(), ["tab-a"]);
            json!({"mode":"cdp"})
        })
        .unwrap();
}

#[test]
fn desktop_authorization_ignores_tabs_without_provider_bindings() {
    let store = BrowserSessionSqliteStore {
        connection: connection(),
    };
    let mut value = populated();
    value["browsers"]["one"]["desktop"] =
        json!({"desktop_id":"desktop","friendly_route_label":"test","generation":1});
    let link = |id: &str, desktop: &str| {
        json!({
            "id":id,"sessionId":"b","tabId":"tab-b",
            "nativeObservation":{"targetDigest":"digest","idempotencyKey":id,
                "providerTarget":{"assignmentId":"assignment","registrationId":"registration",
                    "desktopId":desktop,"lifecycleGeneration":1,"viewingDesktopId":id,"viewingGeneration":2}}
        })
    };
    value["remoteViewTabHandoffs"] = json!({
        "first":link("first","desktop"),"second":link("second","desktop"),
        "expired":link("expired","desktop"),"other":link("other","elsewhere")
    });
    value["remoteViewTabHandoffs"]["expired"]["targetExpired"] = json!(true);
    store.save_session_state(&state(value)).unwrap();
    let scope = store.load_task_scope("a").unwrap();
    assert!(scope.view().tabs.is_empty());
    assert!(scope.view().sessions.contains_key("b"));
    assert_eq!(
        scope
            .view()
            .remote_view_tab_handoffs
            .keys()
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
}
