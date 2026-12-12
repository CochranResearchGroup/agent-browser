use super::*;
use crate::native::browser_host_control;
use agent_browser_service_model::{
    BrowserLaunch, BrowserLaunchCustodyRecord, BrowserLaunchIntent, BrowserSessionState,
};

struct Fixture {
    root: std::path::PathBuf,
    state: BrowserSessionState,
    browser: String,
    handoff: String,
    previous_digest: String,
    operation: Operation,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Ok(path) = browser_host_control::path(&self.browser) {
            let _ = std::fs::remove_file(path);
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("mode-handoff-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let legacy = root.join("state.json");
        std::fs::write(&legacy, r#"{"profiles":{}}"#).unwrap();
        let mut store = BrowserSessionSqliteStore::open_or_migrate(&root, &legacy)
            .unwrap()
            .0;
        let mut before = BrowserSessionState::default();
        let browser = format!("browser-{}", uuid::Uuid::new_v4());
        let handoff = "retained-human".to_string();
        let f: Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        let assignment: agent_browser_service_model::RemoteViewAssignmentRecord =
            serde_json::from_value(f["assignment"].clone()).unwrap();
        before.browsers.insert(browser.clone(),serde_json::from_value(json!({"id":browser,"profileId":"profile","pid":u32::MAX,"cdpEndpoint":"ws://original","activeSessionIds":["task"],"desktop":{"desktop_id":assignment.desktop_id,"generation":assignment.generation,"friendly_route_label":"Synthetic"}})).unwrap());
        before.sessions.insert("task".into(),serde_json::from_value(json!({"id":"task","name":"mode-owner","profileId":"profile","browserId":browser,"createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":u64::MAX,"currentTabId":"tab"})).unwrap());
        before.tabs.insert("tab".into(),serde_json::from_value(json!({"id":"tab","targetId":"old-target","browserId":browser,"sessionId":"task","createdAtMs":1,"lastActivityAtMs":1})).unwrap());
        agent_browser_service_model::retain_remote_view_tab_handoff(
            &mut before,
            &handoff,
            "task",
            "tab",
        )
        .unwrap();
        let target =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&before, &handoff)
                .unwrap();
        let previous_digest =
            agent_browser_service_model::remote_view_native_target_digest(&handoff, &target)
                .unwrap();
        let original = RecordedProcessIdentity {
            pid: u32::MAX,
            start_token: "linux:old:1".into(),
            executable_path: Some("/fixture/chrome".into()),
            browser_family: Some("chrome".into()),
        };
        let binding = Binding {
            profile: BrowserProfileCatalogEntry {
                id: "profile".into(),
                name: "Synthetic".into(),
                user_data_dir: root.to_string_lossy().into_owned(),
                kind: agent_browser_service_model::BrowserProfileKind::Named,
                manual_login_url: None,
            },
            browser: target.browser,
            session: target.session,
            tab: target.tab,
            original: original.clone(),
            original_mode: Mode::Cdp,
            affected_tabs: vec![String::from("tab")],
            selected_build: None,
            previous_build: None,
            profile_data_version: None,
            handoff_targets: Default::default(),
        };
        let identity =
            crate::process_identity::capture_process_identity(std::process::id(), None, None)
                .unwrap();
        let mut state = before;
        let current = state.browsers.get_mut(&browser).unwrap();
        current.pid = identity.pid;
        current.cdp_endpoint = String::new();
        state.tabs.get_mut("tab").unwrap().target_id = "new-native-target".into();
        store.save_session_state(&state).unwrap();
        let intent = BrowserLaunchIntent {
            intent_id: uuid::Uuid::new_v4().to_string(),
            profile_id: "profile".into(),
            assignment,
        };
        let mut record = BrowserLaunchCustodyRecord::pending(intent).unwrap();
        record
            .observe(&BrowserLaunch {
                browser_id: browser.clone(),
                pid: identity.pid,
                cdp_endpoint: String::new(),
                desktop: state.browsers[&browser].desktop.clone(),
                process_identity: Some(identity.clone()),
            })
            .unwrap();
        record.confirm_publication(&state).unwrap();
        // Qualified process observations use the runtime's custody schema.
        store
            .remote_view_mutation_connection()
            .pragma_update(None, "user_version", 2)
            .unwrap();
        let ledger = json!({"records":{record.intent.intent_id.clone():record}});
        store.remote_view_mutation_connection().execute("INSERT INTO state_documents(kind,schema_version,json)VALUES('browser_launch_custody','agent-browser.browser-launch-custody.v1',?1)",[ledger.to_string()]).unwrap();
        assert_eq!(
            crate::native::browser_launch_custody_store::published_process_identity(
                store.remote_view_mutation_connection(),
                &state.browsers[&browser],
            )
            .unwrap(),
            Some(identity.clone()),
            "fixture must reach actual published process custody"
        );
        let operation = Operation {
            request: Request {
                operation_id: "mode-operation".into(),
                browser_id: browser.clone(),
                profile_id: "profile".into(),
                original_process: serde_json::to_string(&original).unwrap(),
                executable: "/fixture/chrome".into(),
                executable_sha256: None,
                task_ids: vec!["task".into()],
                requested_mode: Mode::CdpFree,
            },
            phase: Phase::Completed,
            replacement: Some(Replacement {
                process_identity: serde_json::to_string(&identity).unwrap(),
                mode: Mode::CdpFree,
                debugging: false,
                native_observation: true,
                native_input: false,
            }),
            close_method: None,
            effective_mode: None,
            effective_executable: None,
            effective_executable_sha256: None,
            failure: None,
            launch_attempts: 1,
            restoring_previous: false,
        };
        let connection = rusqlite::Connection::open(root.join("runtime.mode.sqlite3")).unwrap();
        connection.execute_batch("CREATE TABLE browser_mode_owner_bindings(id TEXT PRIMARY KEY,binding TEXT NOT NULL);CREATE TABLE browser_mode_operations(id TEXT PRIMARY KEY,state TEXT NOT NULL)").unwrap();
        connection
            .execute(
                "INSERT INTO browser_mode_owner_bindings VALUES(?1,?2)",
                ["mode-operation", &serde_json::to_string(&binding).unwrap()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO browser_mode_operations VALUES(?1,?2)",
                [
                    "mode-operation",
                    &serde_json::to_string(&operation).unwrap(),
                ],
            )
            .unwrap();
        let control_path = browser_host_control::path(&browser).unwrap();
        std::fs::create_dir_all(control_path.parent().unwrap()).unwrap();
        browser_host_control::begin_handoff(&browser, &handoff, &previous_digest).unwrap();
        Self {
            root,
            state,
            browser,
            handoff,
            previous_digest,
            operation,
        }
    }
    fn database(&self) -> std::path::PathBuf {
        self.root.join("runtime.sqlite3")
    }
    fn write_operation(&self, operation: &Operation) {
        rusqlite::Connection::open(self.root.join("runtime.mode.sqlite3"))
            .unwrap()
            .execute(
                "UPDATE browser_mode_operations SET state=?1",
                [serde_json::to_string(operation).unwrap()],
            )
            .unwrap();
    }
}
#[test]
fn completed_mode_handoff_rebinds_exact_invitation_and_returns_on_same_link() {
    let f = Fixture::new();
    let before = browser_host_control::read(&f.browser).unwrap();
    assert!(
        !before.human && !before.pause_reads,
        "opening an invitation must not take host control"
    );
    browser_host_control::reconcile_recovered_handoff(&f.database(), &f.state, &f.handoff, 2)
        .unwrap();
    let target =
        agent_browser_service_model::resolve_remote_view_tab_handoff(&f.state, &f.handoff).unwrap();
    let digest =
        agent_browser_service_model::remote_view_native_target_digest(&f.handoff, &target).unwrap();
    assert_ne!(digest, f.previous_digest);
    assert_eq!(
        browser_host_control::handoff_intent(&f.browser, &f.handoff, &digest).unwrap(),
        "interactive"
    );
    let current = browser_host_control::read(&f.browser).unwrap();
    assert_eq!(current.epoch, before.epoch);
    assert_eq!(current.human, before.human);
    assert_eq!(current.pause_reads, before.pause_reads);
    browser_host_control::return_handoff(&f.browser, &f.handoff, &digest, "original-native-return")
        .unwrap();
    browser_host_control::return_handoff(&f.browser, &f.handoff, &digest, "original-native-return")
        .unwrap();
    assert!(!browser_host_control::read(&f.browser).unwrap().human);
}
#[test]
fn completed_mode_handoff_refuses_unsettled_or_different_mode_lineage() {
    for case in [
        "phase",
        "task",
        "profile",
        "browser",
        "replacement",
        "original",
        "posture",
    ] {
        let f = Fixture::new();
        let mut operation = f.operation.clone();
        match case {
            "phase" => operation.phase = Phase::ReplacementPending,
            "task" => operation.request.task_ids = vec!["other".into()],
            "profile" => operation.request.profile_id = "other".into(),
            "browser" => operation.request.browser_id = "other".into(),
            "replacement" => {
                operation.replacement.as_mut().unwrap().process_identity =
                    operation.request.original_process.clone()
            }
            "original" => operation.request.original_process = "{}".into(),
            "posture" => operation.replacement.as_mut().unwrap().debugging = true,
            _ => unreachable!(),
        };
        f.write_operation(&operation);
        let before = std::fs::read(browser_host_control::path(&f.browser).unwrap()).unwrap();
        assert!(
            browser_host_control::reconcile_recovered_handoff(
                &f.database(),
                &f.state,
                &f.handoff,
                2
            )
            .is_err(),
            "{case}"
        );
        assert_eq!(
            std::fs::read(browser_host_control::path(&f.browser).unwrap()).unwrap(),
            before,
            "{case}"
        );
    }
}

#[test]
fn completed_mode_handoff_keeps_a_returned_invitation_passive() {
    let f = Fixture::new();
    browser_host_control::return_handoff(
        &f.browser,
        &f.handoff,
        &f.previous_digest,
        "before-mode-return",
    )
    .unwrap();
    let before = browser_host_control::read(&f.browser).unwrap();
    browser_host_control::reconcile_recovered_handoff(&f.database(), &f.state, &f.handoff, 2)
        .unwrap();
    let target =
        agent_browser_service_model::resolve_remote_view_tab_handoff(&f.state, &f.handoff).unwrap();
    let digest =
        agent_browser_service_model::remote_view_native_target_digest(&f.handoff, &target).unwrap();
    assert_eq!(
        browser_host_control::handoff_intent(&f.browser, &f.handoff, &digest).unwrap(),
        "view"
    );
    let current = browser_host_control::read(&f.browser).unwrap();
    assert_eq!(current.epoch, before.epoch);
    assert!(!current.human && !current.pause_reads);
    browser_host_control::return_handoff(&f.browser, &f.handoff, &digest, "later-native-return")
        .unwrap();
    assert_eq!(
        browser_host_control::read(&f.browser).unwrap().epoch,
        before.epoch
    );
}

#[test]
fn pending_mode_handoff_exposes_only_exact_missing_original_without_mutation() {
    for case in [
        "exact",
        "other_owner",
        "missing_owner",
        "shared",
        "task",
        "phase",
        "launched",
        "replacement",
        "forced",
        "changed",
        "unfrozen",
        "alive",
        "ambiguous",
    ] {
        let mut f = Fixture::new();
        let modes = rusqlite::Connection::open(f.root.join("runtime.mode.sqlite3")).unwrap();
        let raw: String = modes
            .query_row("SELECT binding FROM browser_mode_owner_bindings", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut binding: Binding = serde_json::from_str(&raw).unwrap();
        f.state
            .browsers
            .insert(f.browser.clone(), binding.browser.clone());
        f.state
            .tabs
            .insert(binding.tab.id.clone(), binding.tab.clone());
        f.state
            .profile_operation_ids
            .insert("profile".into(), "mode-operation".into());
        if case == "alive" {
            let identity =
                crate::process_identity::capture_process_identity(std::process::id(), None, None)
                    .unwrap();
            binding.original = identity.clone();
            binding.browser.pid = identity.pid;
            f.state
                .browsers
                .insert(f.browser.clone(), binding.browser.clone());
        }
        binding.handoff_targets.insert(
            f.handoff.clone(),
            FrozenHandoffTarget {
                browser: binding.browser.clone(),
                session: binding.session.clone(),
                tab: binding.tab.clone(),
            },
        );
        let mut operation = f.operation.clone();
        operation.phase = Phase::ClosePrompt;
        operation.launch_attempts = 0;
        operation.replacement = None;
        operation.close_method = Some(crate::native::browser_mode_operation::CloseMethod::Graceful);
        operation.request.original_process = serde_json::to_string(&binding.original).unwrap();
        match case {
            "other_owner" => {
                f.state
                    .profile_operation_ids
                    .insert("profile".into(), "other".into());
            }
            "missing_owner" => {
                f.state.profile_operation_ids.remove("profile");
            }
            "shared" => {
                f.state.shared_browser_ids.insert(f.browser.clone());
            }
            "task" => operation.request.task_ids.push("other".into()),
            "phase" => operation.phase = Phase::Prepared,
            "launched" => operation.launch_attempts = 1,
            "replacement" => operation.replacement = f.operation.replacement.clone(),
            "forced" => {
                operation.close_method =
                    Some(crate::native::browser_mode_operation::CloseMethod::Forced)
            }
            "changed" => f.state.tabs.get_mut("tab").unwrap().target_id = "other".into(),
            "unfrozen" => binding.handoff_targets.clear(),
            _ => {}
        }
        modes
            .execute(
                "UPDATE browser_mode_owner_bindings SET binding=?1",
                [serde_json::to_string(&binding).unwrap()],
            )
            .unwrap();
        f.write_operation(&operation);
        if case == "ambiguous" {
            operation.request.operation_id = "second".into();
            modes
                .execute(
                    "INSERT INTO browser_mode_operations VALUES('second',?1)",
                    [serde_json::to_string(&operation).unwrap()],
                )
                .unwrap();
        }
        drop(modes);
        let before = std::fs::read(f.root.join("runtime.mode.sqlite3")).unwrap();
        let control = std::fs::read(browser_host_control::path(&f.browser).unwrap()).unwrap();
        let state = f.state.clone();
        let connection = rusqlite::Connection::open(f.database()).unwrap();
        let proof = pending_mode_handoff_proof(&connection, &f.state, &f.handoff).unwrap();
        assert_eq!(
            proof,
            if case == "exact" {
                Some("mode-operation".into())
            } else {
                None
            },
            "{case}"
        );
        assert_eq!(f.state, state, "{case}");
        assert_eq!(
            std::fs::read(f.root.join("runtime.mode.sqlite3")).unwrap(),
            before,
            "{case}"
        );
        assert_eq!(
            std::fs::read(browser_host_control::path(&f.browser).unwrap()).unwrap(),
            control,
            "{case}"
        );
    }
}

#[test]
fn publication_readback_ignores_unrelated_peer_state_but_rejects_changed_browser() {
    for changed_browser in [false, true] {
        let f = Fixture::new();
        let store = BrowserSessionSqliteStore::open_or_migrate(&f.root, &f.root.join("state.json"))
            .unwrap()
            .0;
        let baseline = store.load_session_state().unwrap();
        let mut peer = baseline.clone();
        peer.next_session_sequence += 1;
        if changed_browser {
            peer.browsers.get_mut(&f.browser).unwrap().pid = u32::MAX - 1;
        }
        store.save_session_state(&peer).unwrap();
        let result = published_replacement(
            &f.database(),
            &baseline.browsers[&f.browser],
            &f.operation.request,
            f.operation.replacement.as_ref().unwrap(),
        );
        if changed_browser {
            assert!(
                result.is_err(),
                "a different process must not count as published"
            );
        } else {
            assert_eq!(
                result,
                Ok(true),
                "unrelated peer bookkeeping must not veto exact publication"
            );
        }
    }
}

fn unobserved_roundtrip_fixture() -> Fixture {
    let mut f = Fixture::new();
    // Single replacement is a positive control at the real invitation owner.
    browser_host_control::reconcile_recovered_handoff(&f.database(), &f.state, &f.handoff, 2)
        .unwrap();
    let modes = rusqlite::Connection::open(f.root.join("runtime.mode.sqlite3")).unwrap();
    let raw: String = modes
        .query_row("SELECT binding FROM browser_mode_owner_bindings", [], |r| {
            r.get(0)
        })
        .unwrap();
    let original: Binding = serde_json::from_str(&raw).unwrap();
    // Start Off, then retain only the On and Off replacements.
    let mut binding = original;
    binding.browser.cdp_endpoint.clear();
    binding.original_mode = Mode::CdpFree;
    let initial = agent_browser_service_model::RemoteViewTabHandoffTarget {
        browser: binding.browser.clone(),
        session: binding.session.clone(),
        tab: binding.tab.clone(),
    };
    let previous_digest =
        agent_browser_service_model::remote_view_native_target_digest(&f.handoff, &initial)
            .unwrap();
    f.previous_digest = previous_digest.clone();
    std::fs::remove_file(browser_host_control::path(&f.browser).unwrap()).unwrap();
    browser_host_control::begin_handoff(&f.browser, &f.handoff, &previous_digest).unwrap();
    modes
        .execute_batch(
            "DELETE FROM browser_mode_operations; DELETE FROM browser_mode_owner_bindings",
        )
        .unwrap();
    for index in 0..2 {
        let mut operation = f.operation.clone();
        let id = format!("mode-operation-{index}");
        operation.request.operation_id = id.clone();
        operation.request.original_process = serde_json::to_string(&binding.original).unwrap();
        let mode = if index == 0 { Mode::Cdp } else { Mode::CdpFree };
        operation.request.requested_mode = mode.clone();
        let identity = if index == 1 {
            serde_json::from_str::<RecordedProcessIdentity>(
                &f.operation.replacement.as_ref().unwrap().process_identity,
            )
            .unwrap()
        } else {
            RecordedProcessIdentity {
                pid: u32::MAX - index - 1,
                start_token: format!("linux:intermediate:{index}"),
                executable_path: Some("/fixture/chrome".into()),
                browser_family: Some("chrome".into()),
            }
        };
        operation.replacement = Some(Replacement {
            process_identity: serde_json::to_string(&identity).unwrap(),
            mode: mode.clone(),
            debugging: mode == Mode::Cdp,
            native_observation: true,
            native_input: false,
        });
        binding.handoff_targets.insert(
            f.handoff.clone(),
            FrozenHandoffTarget {
                browser: binding.browser.clone(),
                session: binding.session.clone(),
                tab: binding.tab.clone(),
            },
        );
        modes
            .execute(
                "INSERT INTO browser_mode_owner_bindings VALUES(?1,?2)",
                [&id, &serde_json::to_string(&binding).unwrap()],
            )
            .unwrap();
        modes
            .execute(
                "INSERT INTO browser_mode_operations VALUES(?1,?2)",
                [&id, &serde_json::to_string(&operation).unwrap()],
            )
            .unwrap();
        binding.browser.pid = identity.pid;
        binding.browser.cdp_endpoint = if mode == Mode::Cdp {
            "ws://intermediate".into()
        } else {
            String::new()
        };
        binding.tab.target_id = format!("intermediate-target-{index}");
        binding.original = identity;
        binding.original_mode = mode;
    }
    f
}

#[test]
fn retained_invitation_survives_unobserved_off_on_off_replacements() {
    for disposition in ["invited", "human", "returned"] {
        let f = unobserved_roundtrip_fixture();
        if disposition == "human" {
            let epoch = browser_host_control::read(&f.browser).unwrap().epoch;
            browser_host_control::change(
                &f.browser,
                "takeover",
                epoch,
                "host-fixture",
                "explicit host control before mode replacement",
                true,
            )
            .unwrap();
        }
        let returned = disposition == "returned";
        if returned {
            browser_host_control::return_handoff(
                &f.browser,
                &f.handoff,
                &f.previous_digest,
                "before-roundtrip-return",
            )
            .unwrap();
        }
        let control = browser_host_control::read(&f.browser).unwrap();
        assert_eq!(control.human, disposition == "human");
        assert_eq!(control.pause_reads, disposition == "human");
        let result = browser_host_control::reconcile_recovered_handoff(
            &f.database(),
            &f.state,
            &f.handoff,
            3,
        );
        assert_eq!(
            result,
            Ok(()),
            "same invitation must rejoin after retained Off/On/Off without opening another link"
        );
        let after = browser_host_control::read(&f.browser).unwrap();
        assert_eq!(after.epoch, control.epoch);
        assert_eq!(after.human, control.human);
        assert_eq!(after.pause_reads, control.pause_reads);
        let target =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&f.state, &f.handoff)
                .unwrap();
        let digest =
            agent_browser_service_model::remote_view_native_target_digest(&f.handoff, &target)
                .unwrap();
        assert_eq!(
            browser_host_control::handoff_intent(&f.browser, &f.handoff, &digest).unwrap(),
            if returned { "view" } else { "interactive" }
        );
    }
}

#[test]
fn unobserved_roundtrip_refuses_broken_or_ambiguous_history_without_changing_invitation() {
    for case in [
        "missing_middle",
        "pending_middle",
        "changed_middle_identity",
        "changed_handoff_target",
        "ambiguous",
    ] {
        let f = unobserved_roundtrip_fixture();
        let epoch = browser_host_control::read(&f.browser).unwrap().epoch;
        browser_host_control::change(
            &f.browser,
            "takeover",
            epoch,
            "host-fixture",
            "explicit host control before refused history",
            true,
        )
        .unwrap();
        let modes = rusqlite::Connection::open(f.root.join("runtime.mode.sqlite3")).unwrap();
        let raw: String = modes
            .query_row(
                "SELECT binding FROM browser_mode_owner_bindings WHERE id='mode-operation-0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut first_binding: Binding = serde_json::from_str(&raw).unwrap();
        let raw: String = modes
            .query_row(
                "SELECT state FROM browser_mode_operations WHERE id='mode-operation-0'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut first_operation: Operation = serde_json::from_str(&raw).unwrap();
        match case {
            "missing_middle" => {
                modes
                    .execute(
                        "DELETE FROM browser_mode_operations WHERE id='mode-operation-0'",
                        [],
                    )
                    .unwrap();
            }
            "pending_middle" => {
                first_operation.phase = Phase::ReplacementPending;
                modes
                    .execute(
                        "UPDATE browser_mode_operations SET state=?1 WHERE id='mode-operation-0'",
                        [serde_json::to_string(&first_operation).unwrap()],
                    )
                    .unwrap();
            }
            "changed_middle_identity" => {
                let raw: String = modes.query_row("SELECT binding FROM browser_mode_owner_bindings WHERE id='mode-operation-1'", [], |r| r.get(0)).unwrap();
                let mut last_binding: Binding = serde_json::from_str(&raw).unwrap();
                last_binding.original.start_token = "linux:different:1".into();
                let raw: String = modes
                    .query_row(
                        "SELECT state FROM browser_mode_operations WHERE id='mode-operation-1'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                let mut last_operation: Operation = serde_json::from_str(&raw).unwrap();
                last_operation.request.original_process =
                    serde_json::to_string(&last_binding.original).unwrap();
                modes.execute("UPDATE browser_mode_owner_bindings SET binding=?1 WHERE id='mode-operation-1'", [serde_json::to_string(&last_binding).unwrap()]).unwrap();
                modes
                    .execute(
                        "UPDATE browser_mode_operations SET state=?1 WHERE id='mode-operation-1'",
                        [serde_json::to_string(&last_operation).unwrap()],
                    )
                    .unwrap();
            }
            "changed_handoff_target" => {
                first_binding
                    .handoff_targets
                    .get_mut(&f.handoff)
                    .unwrap()
                    .tab
                    .id = "another-tab".into();
                modes.execute("UPDATE browser_mode_owner_bindings SET binding=?1 WHERE id='mode-operation-0'", [serde_json::to_string(&first_binding).unwrap()]).unwrap();
            }
            "ambiguous" => {
                first_operation.request.operation_id = "competing-mode".into();
                modes
                    .execute(
                        "INSERT INTO browser_mode_owner_bindings VALUES('competing-mode',?1)",
                        [serde_json::to_string(&first_binding).unwrap()],
                    )
                    .unwrap();
                modes
                    .execute(
                        "INSERT INTO browser_mode_operations VALUES('competing-mode',?1)",
                        [serde_json::to_string(&first_operation).unwrap()],
                    )
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let control_path = browser_host_control::path(&f.browser).unwrap();
        let before = std::fs::read(&control_path).unwrap();
        assert!(
            browser_host_control::reconcile_recovered_handoff(
                &f.database(),
                &f.state,
                &f.handoff,
                3
            )
            .is_err(),
            "{case}"
        );
        assert_eq!(std::fs::read(control_path).unwrap(), before, "{case}");
    }
}
