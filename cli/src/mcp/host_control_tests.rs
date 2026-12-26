//! Public MCP control reconciliation using an isolated existing-owner transport.
use super::*;
use crate::native::browser_session_store::BrowserSessionSqliteStore;
use agent_browser_service_model::BrowserSessionState;
use std::io::{BufRead, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

struct Fixture {
    root: std::path::PathBuf,
    child: std::process::Child,
    commands: Arc<Mutex<Vec<Value>>>,
    response: Arc<Mutex<Value>>,
    publication: Arc<Mutex<Option<&'static str>>>,
    stop: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
    _guard: crate::test_utils::EnvGuard<'static>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(server) = self.server.take() {
            server.join().unwrap();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!("control611-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let executable = root.join("chrome");
    std::fs::copy("/bin/sleep", &executable).unwrap();
    let child = std::process::Command::new(&executable)
        // Outlives a slow run. The fixture ends it on drop.
        .arg("3600")
        .spawn()
        .unwrap();
    let crate::process_identity::ProcessObservation::Observed(process) =
        crate::process_identity::observe_process(child.id())
    else {
        panic!("owned process")
    };
    let guard = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        "AGENT_BROWSER_SOCKET_DIR",
        "AGENT_BROWSER_RUNTIME_HOST",
    ]);
    guard.set("HOME", root.to_str().unwrap());
    guard.set("AGENT_BROWSER_HOME", root.to_str().unwrap());
    guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let sockets = root.join("sockets");
    std::fs::create_dir_all(&sockets).unwrap();
    guard.set("AGENT_BROWSER_SOCKET_DIR", sockets.to_str().unwrap());
    guard.set("AGENT_BROWSER_RUNTIME_HOST", "0");
    let mut state = serde_json::to_value(BrowserSessionState::default()).unwrap();
    state["sessions"] = json!({"task":{"id":"task","name":"reconcile611","profileId":"profile","browserId":"browser","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":0,"currentTabId":"tab"}});
    state["browsers"] = json!({"browser":{"id":"browser","profileId":"profile","pid":child.id(),"cdpEndpoint":"","desktop":null,"activeSessionIds":["task"]}});
    state["tabs"] = json!({"tab":{"id":"tab","targetId":"target","browserId":"browser","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1}});
    state["sharedBrowserIds"] = json!(["browser"]);
    state["adoptedBrowserProcessIdentities"] = json!({"browser":{"profileId":"profile","cdpEndpoint":"","process":{"pid":process.pid,"startToken":process.start_token,"executablePath":process.executable_path,"browserFamily":process.browser_family}}});
    BrowserSessionSqliteStore::default_sqlite()
        .unwrap()
        .save_session_state(&serde_json::from_value(state).unwrap())
        .unwrap();
    // A completed owned dispatcher gives positive original-owner absence.
    let mut dispatcher = std::process::Command::new("/bin/true").spawn().unwrap();
    let pid = dispatcher.id();
    dispatcher.wait().unwrap();
    let path = control::path("browser").unwrap();
    std::fs::write(path,json!({"epoch":2,"human":false,"pauseReads":false,"awaitingObservation":false,"actor":"fixture","reason":"returned","flights":{"original":"uncertain_no_replay"},"owners":{"original":[pid,"fixture-original-start"]},"audit":[]}).to_string()).unwrap();
    let listener =
        std::os::unix::net::UnixListener::bind(crate::connection::get_socket_path("reconcile611"))
            .unwrap();
    listener.set_nonblocking(true).unwrap();
    let key = crate::runtime_host::endpoint_key("reconcile611");
    std::fs::write(
        sockets.join(format!("{key}.pid")),
        std::process::id().to_string(),
    )
    .unwrap();
    std::fs::write(
        sockets.join(format!("{key}.version")),
        env!("CARGO_PKG_VERSION"),
    )
    .unwrap();
    crate::connection::write_daemon_auth_token("reconcile611", "fixture-token").unwrap();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let observed = commands.clone();
    let response = Arc::new(Mutex::new(
        json!({"success":true,"data":{"url":"https://example.test/retained"}}),
    ));
    let reply = response.clone();
    let publication = Arc::new(Mutex::new(None));
    let publish = publication.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let server = std::thread::spawn(move || {
        while !stopped.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_millis(100)))
                        .unwrap();
                    let mut line = String::new();
                    if std::io::BufReader::new(&stream)
                        .read_line(&mut line)
                        .is_ok()
                        && !line.is_empty()
                    {
                        let command: Value = serde_json::from_str(&line).unwrap();
                        let admission = BrowserSessionSqliteStore::default_sqlite()
                            .and_then(|store| store.load_session_state())
                            .and_then(|state| {
                                control::check_state(&state, "reconcile611", &command)
                            });
                        observed.lock().unwrap().push(command);
                        if let Err(error) = admission {
                            writeln!(stream, "{}", json!({"success":false,"error":error})).unwrap();
                            continue;
                        }
                        if let Some(change) = *publish.lock().unwrap() {
                            let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
                            let mut state =
                                serde_json::to_value(store.load_session_state().unwrap()).unwrap();
                            match change {
                                "activity" => {
                                    state["sessions"]["task"]["lastActivityAtMs"] = json!(2);
                                    state["sessions"]["task"]["expiresAtMs"] = json!(200);
                                    state["tabs"]["tab"]["lastActivityAtMs"] = json!(2);
                                }
                                "target" => {
                                    state["tabs"]["tab"]["targetId"] = json!("another-target")
                                }
                                "process" => {
                                    state["adoptedBrowserProcessIdentities"]["browser"]["process"]
                                        ["startToken"] = json!("another-process-instance")
                                }
                                "epoch" => {
                                    let path = control::path("browser").unwrap();
                                    let mut current: Value =
                                        serde_json::from_slice(&std::fs::read(&path).unwrap())
                                            .unwrap();
                                    current["epoch"] = json!(3);
                                    std::fs::write(path, current.to_string()).unwrap();
                                }
                                _ => panic!("unsupported fixture publication"),
                            }
                            store
                                .save_session_state(&serde_json::from_value(state).unwrap())
                                .unwrap();
                        }

                        let mut bytes = serde_json::to_vec(&*reply.lock().unwrap()).unwrap();
                        bytes.push(b'\n');
                        let _ = stream.write_all(&bytes);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(error) => panic!("fixture transport: {error}"),
            }
        }
    });
    Fixture {
        root,
        child,
        commands,
        response,
        publication,
        stop,
        server: Some(server),
        _guard: guard,
    }
}
fn request() -> Value {
    json!({"jsonrpc":"2.0","id":611,"method":"tools/call","params":{"name":"browser_control","arguments":{"taskId":"task","operation":"reconcile","expectedEpoch":2,"actor":"fixture-owner","reason":"Freshly observe terminal original without replay","requestId":"original"}}})
}
fn call(request: Value) -> Value {
    crate::mcp::handle_jsonrpc_line(&request.to_string(), "unused").unwrap()
}
fn read_control() -> Value {
    serde_json::from_slice(&std::fs::read(control::path("browser").unwrap()).unwrap()).unwrap()
}
#[test]
fn terminal_control611_public_reconcile_preserves_original_without_human_return() {
    let f = fixture();
    let result = call(request());
    assert!(result.get("error").is_none(), "{result}");
    let status: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["data"]["control"]["epoch"], 2);
    assert_eq!(status["data"]["control"]["owner"], "agent");
    assert_eq!(status["data"]["control"]["pendingOutcomeCount"], 0);
    let retained = read_control();
    assert_eq!(
        retained["flights"]["original"],
        "observed_uncertain_no_replay"
    );
    assert!(retained["owners"]["original"].is_array());
    assert_eq!(retained["audit"][0]["operation"], "reconcile");
    let briefing = call(
        json!({"jsonrpc":"2.0","id":612,"method":"tools/call","params":{"name":"browser_command","arguments":{"taskId":"task","action":"task_briefing"}}}),
    );
    let briefing: Value =
        serde_json::from_str(briefing["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        briefing["data"]["uncertainOperations"][0]["operationId"],
        "original"
    );
    assert_eq!(
        briefing["data"]["uncertainOperations"][0]["retryAllowed"],
        false
    );
    assert_eq!(
        briefing["data"]["uncertainOperations"][0]["state"],
        "observed_uncertain_no_replay"
    );
    let commands = f.commands.lock().unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["action"], "url");
    assert_eq!(commands[0]["targetId"], "target");
    assert_eq!(commands[0]["sessionId"], "task");
}

#[test]
fn terminal_control611_public_refusals_keep_original_and_never_dispatch_input() {
    for (case, expected) in [
        ("human", "browser_control_human"),
        ("active", "browser_control_dispatch_still_in_flight"),
        ("unknown_owner", "browser_control_dispatch_owner_unknown"),
        ("stale_epoch", "browser_control_epoch_changed"),
        (
            "original_process_missing",
            "browser_control_original_process_required",
        ),
        ("cross_target", "browser_control_original_target_required"),
    ] {
        let f = fixture();
        let mut original = read_control();
        match case {
            "human" => original["human"] = json!(true),
            "active" => {
                let crate::process_identity::ProcessObservation::Observed(owner) =
                    crate::process_identity::observe_process(std::process::id())
                else {
                    panic!("fixture owner")
                };
                original["owners"]["original"] = json!([owner.pid, owner.start_token.unwrap()]);
            }
            "unknown_owner" => {
                original["owners"] = json!({});
            }
            _ => {}
        }
        std::fs::write(control::path("browser").unwrap(), original.to_string()).unwrap();
        if matches!(case, "original_process_missing" | "cross_target") {
            let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
            let mut state = serde_json::to_value(store.load_session_state().unwrap()).unwrap();
            if case == "original_process_missing" {
                state["adoptedBrowserProcessIdentities"] = json!({});
            } else {
                state["tabs"]["tab"]["browserId"] = json!("another-browser");
            }
            store
                .save_session_state(&serde_json::from_value(state).unwrap())
                .unwrap();
        }
        let mut intent = request();
        if case == "stale_epoch" {
            intent["params"]["arguments"]["expectedEpoch"] = json!(1);
        }
        let result = call(intent);
        assert!(result.to_string().contains(expected), "{case}: {result}");
        assert_eq!(
            read_control(),
            original,
            "{case} must retain original control/history"
        );
        assert!(
            f.commands.lock().unwrap().is_empty(),
            "{case} must refuse before any transport"
        );
    }
}

#[test]
fn terminal_control611_public_reused_dispatcher_reconciles_once_without_retry() {
    let f = fixture();
    let mut original = read_control();
    original["owners"]["original"] = json!([std::process::id(), "previous-process-instance"]);
    std::fs::write(control::path("browser").unwrap(), original.to_string()).unwrap();
    let first = call(request());
    assert!(first.get("error").is_none(), "{first}");
    let observed = read_control();
    let second = call(request());
    assert!(second
        .to_string()
        .contains("browser_control_outcome_already_observed"));
    assert_eq!(read_control(), observed);
    assert_eq!(f.commands.lock().unwrap().len(), 1);
}

#[test]
fn terminal_control611_public_wrong_or_nonlive_observation_keeps_uncertainty() {
    for response in [
        json!({"url":"https://example.test/other","targetId":"other-target"}),
        json!({"url":"https://example.test/retained","urlObserved":false}),
        json!({"mode":"cdp_free"}),
    ] {
        let f = fixture();
        let original = read_control();
        *f.response.lock().unwrap() = json!({"success":true,"data":response});
        let result = call(request());
        assert!(
            result
                .to_string()
                .contains("browser_control_fresh_target_observation_required"),
            "{result}"
        );
        assert_eq!(read_control(), original);
        let commands = f.commands.lock().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["action"], "url");
        assert_eq!(commands[0]["retainedTaskOnly"], true);
    }
}

#[test]
fn terminal_control611_public_activity_publication_keeps_stable_identity() {
    let f = fixture();
    *f.publication.lock().unwrap() = Some("activity");
    let result = call(request());
    assert!(result.get("error").is_none(), "{result}");
    assert_eq!(
        read_control()["flights"]["original"],
        "observed_uncertain_no_replay"
    );
    assert_eq!(read_control()["epoch"], 2);
    assert_eq!(f.commands.lock().unwrap().len(), 1);
}
#[test]
fn terminal_control611_public_target_process_epoch_races_preserve_original() {
    for (change, expected) in [
        ("target", "browser_control_observation_target_changed"),
        ("process", "browser_control_original_process_changed"),
        ("epoch", "browser_control_epoch_changed"),
    ] {
        let f = fixture();
        *f.publication.lock().unwrap() = Some(change);
        let result = call(request());
        assert!(result.to_string().contains(expected), "{change}: {result}");
        let control = read_control();
        assert_eq!(control["flights"]["original"], "uncertain_no_replay");
        assert_eq!(control["audit"], json!([]));
        let commands = f.commands.lock().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["action"], "url");
    }
}

#[test]
fn terminal_request619_public_completed_ordinary_request_with_live_supervisor_reconciles() {
    for (action, created, completed, human_return) in [
        ("click", 1_u64, 2_u64, false),
        ("evaluate", 1, 2, false),
        ("check", 1, 2, false),
        // A guest UTC correction changes diagnostic ordering, not the owner's
        // terminal dispatcher/original proof or permission to observe it.
        ("fill", 2_000, 1_000, true),
        ("type", 1_000, 2_000, false),
    ] {
        let f = fixture();
        let crate::process_identity::ProcessObservation::Observed(owner) =
            crate::process_identity::observe_process(std::process::id())
        else {
            panic!("owner")
        };
        let mut original = read_control();
        original["owners"]["original"] = json!([owner.pid, owner.start_token]);
        std::fs::write(control::path("browser").unwrap(), original.to_string()).unwrap();
        BrowserSessionSqliteStore::default_sqlite().unwrap().mutate_session_state(|state| {
        let identity = state.adopted_browser_process_identities["browser"].process.clone();
        let value = json!({"requestId":"original","taskId":"task","profileId":"profile","browserId":"browser","tabId":"tab","targetId":"target","processPid":identity.pid,"processIdentity":identity,"controlEpoch":2,"action":action,"fingerprint":"a".repeat(64),"state":"uncertain","createdAtMs":created,"completedAtMs":completed,"evidenceReferences":{}});
        state.task_operations.entry("task".into()).or_default().insert("original".into(), serde_json::from_value(value).unwrap());
        Ok(())
    }).unwrap();
        let mut observed_request = request();
        if human_return {
            // An explicit hosted takeover and return advance the epoch.
            // A native viewer's independent eye never pauses the task.
            let origin = control::read("browser").unwrap().epoch;
            let held = control::change(
                "browser",
                "takeover",
                origin,
                "operator",
                "hosted pause",
                false,
            )
            .unwrap();
            observed_request["params"]["arguments"]["expectedEpoch"] = json!(held);
            let rejection = call(observed_request.clone());
            assert!(
                rejection.to_string().contains("browser_control_human"),
                "{rejection}"
            );
            assert!(f.commands.lock().unwrap().is_empty());
            control::change(
                "browser",
                "return",
                held,
                "operator",
                "return hosted task",
                false,
            )
            .unwrap();
            let returned = control::read("browser").unwrap();
            assert!(returned.awaiting_observation);
            observed_request["params"]["arguments"]["expectedEpoch"] = json!(returned.epoch);
        }
        let result = call(observed_request);
        assert!(result.get("error").is_none(), "{result}");
        assert_eq!(
            read_control()["flights"]["original"],
            "observed_uncertain_no_replay"
        );
        let commands = f.commands.lock().unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(
            commands[0]["action"], "url",
            "Reconciliation observes, never redispatches {action}"
        );
        let retained = BrowserSessionSqliteStore::default_sqlite()
            .unwrap()
            .load_session_state()
            .unwrap();
        let original = &retained.task_operations["task"]["original"];
        assert_eq!(
            original.state,
            agent_browser_service_model::BrowserTaskOperationState::Uncertain
        );
        assert_eq!(original.action, action);
        assert_eq!(
            original.control_epoch, 2,
            "Historical original generation is immutable"
        );
        assert!(!control::read("browser").unwrap().awaiting_observation);
        assert_eq!(original.created_at_ms, created);
        assert_eq!(original.completed_at_ms, Some(completed));
    }
}

#[test]
fn terminal_request619_public_incomplete_or_private_request_keeps_live_dispatch_guard() {
    for case in [
        "pending",
        "native",
        "unregistered_action",
        "missing_completion",
        "future_epoch",
        "reset_epoch",
        "target",
        "active_flight",
    ] {
        let f = fixture();
        let crate::process_identity::ProcessObservation::Observed(owner) =
            crate::process_identity::observe_process(std::process::id())
        else {
            panic!("owner")
        };
        let mut original = read_control();
        original["owners"]["original"] = json!([owner.pid, owner.start_token]);
        std::fs::write(control::path("browser").unwrap(), original.to_string()).unwrap();
        BrowserSessionSqliteStore::default_sqlite().unwrap().mutate_session_state(|state| {
        let identity = state.adopted_browser_process_identities["browser"].process.clone();
        let value = json!({"requestId":"original","taskId":"task","profileId":"profile","browserId":"browser","tabId":"tab","targetId":"target","processPid":identity.pid,"processIdentity":identity,"controlEpoch":2,"action":"fill","fingerprint":"a".repeat(64),"state":"uncertain","createdAtMs":1,"completedAtMs":2,"evidenceReferences":{}});
        state.task_operations.entry("task".into()).or_default().insert("original".into(), serde_json::from_value(value).unwrap());
        Ok(())
    }).unwrap();
        if matches!(case, "active_flight" | "reset_epoch") {
            let mut control_state = read_control();
            if case == "active_flight" {
                control_state["flights"]["original"] = json!("dispatched");
            } else {
                control_state["epoch"] = json!(0);
            }
            std::fs::write(control::path("browser").unwrap(), control_state.to_string()).unwrap();
        } else {
            BrowserSessionSqliteStore::default_sqlite()
                .unwrap()
                .mutate_session_state(|state| {
                    let row = state
                        .task_operations
                        .get_mut("task")
                        .unwrap()
                        .get_mut("original")
                        .unwrap();
                    match case {
                        "pending" => {
                            row.state =
                                agent_browser_service_model::BrowserTaskOperationState::Pending
                        }
                        "native" => row.action = "native_input".into(),
                        "unregistered_action" => row.action = "unreviewed_private_input".into(),
                        "missing_completion" => row.completed_at_ms = None,
                        "future_epoch" => row.control_epoch = 3,
                        "target" => row.target_id = "other".into(),
                        _ => unreachable!(),
                    }
                    Ok(())
                })
                .unwrap();
        }
        let before = read_control();
        let mut observed_request = request();
        if case == "reset_epoch" {
            observed_request["params"]["arguments"]["expectedEpoch"] = json!(0);
        }
        let result = call(observed_request);
        assert!(
            result
                .to_string()
                .contains("browser_control_dispatch_still_in_flight"),
            "{case}: {result}"
        );
        assert_eq!(read_control(), before);
        assert!(f.commands.lock().unwrap().is_empty());
    }
}

#[test]
fn terminal_request619_public_peer_task_cannot_clear_original_completed_click() {
    let f = fixture();
    let crate::process_identity::ProcessObservation::Observed(owner) =
        crate::process_identity::observe_process(std::process::id())
    else {
        panic!("owner")
    };
    let mut original = read_control();
    original["owners"]["original"] = json!([owner.pid, owner.start_token]);
    std::fs::write(control::path("browser").unwrap(), original.to_string()).unwrap();
    BrowserSessionSqliteStore::default_sqlite().unwrap().mutate_session_state(|state| {
        let identity = state.adopted_browser_process_identities["browser"].process.clone();
        let value = json!({"requestId":"original","taskId":"task","profileId":"profile","browserId":"browser","tabId":"tab","targetId":"target","processPid":identity.pid,"processIdentity":identity,"controlEpoch":2,"action":"click","fingerprint":"a".repeat(64),"state":"uncertain","createdAtMs":1,"completedAtMs":2,"evidenceReferences":{}});
        state.task_operations.entry("task".into()).or_default().insert("original".into(), serde_json::from_value(value).unwrap());
        let mut document = serde_json::to_value(&*state).unwrap();
        document["sessions"]["peer"] = document["sessions"]["task"].clone();
        document["sessions"]["peer"]["id"] = json!("peer");
        document["sessions"]["peer"]["currentTabId"] = json!("peer-tab");
        document["tabs"]["peer-tab"] = document["tabs"]["tab"].clone();
        document["tabs"]["peer-tab"]["id"] = json!("peer-tab");
        document["tabs"]["peer-tab"]["sessionId"] = json!("peer");
        document["tabs"]["peer-tab"]["targetId"] = json!("peer-target");
        document["browsers"]["browser"]["activeSessionIds"] = json!(["task", "peer"]);
        *state = serde_json::from_value(document).unwrap();
        Ok(())
    }).unwrap();
    let before = read_control();
    let mut peer_request = request();
    peer_request["params"]["arguments"]["taskId"] = json!("peer");
    let result = call(peer_request);
    assert!(
        result
            .to_string()
            .contains("browser_control_dispatch_still_in_flight"),
        "{result}"
    );
    assert_eq!(read_control(), before);
    assert!(f.commands.lock().unwrap().is_empty());
}

fn shared_task_receipts(action: &str) {
    BrowserSessionSqliteStore::default_sqlite()
        .unwrap()
        .mutate_session_state(|state| {
            let mut peer = state.sessions["task"].clone();
            peer.id = "peer".into();
            peer.name = "peer-lane".into();
            peer.current_tab_id = Some("peer-tab".into());
            state.sessions.insert(peer.id.clone(), peer);
            let mut tab = state.tabs["tab"].clone();
            tab.id = "peer-tab".into();
            tab.session_id = "peer".into();
            tab.target_id = "peer-target".into();
            state.tabs.insert(tab.id.clone(), tab);
            state
                .browsers
                .get_mut("browser")
                .unwrap()
                .active_session_ids
                .push("peer".into());
            let identity = &state.adopted_browser_process_identities["browser"].process;
            for (task, id, tab, target, action) in [
                ("task", "original", "tab", "target", action),
                ("peer", "peer-check", "peer-tab", "peer-target", "check"),
            ] {
                let original = json!({"requestId":id,"taskId":task,"profileId":"profile",
                    "browserId":"browser","tabId":tab,"targetId":target,"processPid":identity.pid,
                    "processIdentity":identity,"controlEpoch":2,"action":action,
                    "fingerprint":"a".repeat(64),"state":"uncertain","createdAtMs":1,
                    "completedAtMs":2,"evidenceReferences":{}});
                state
                    .task_operations
                    .entry(task.into())
                    .or_default()
                    .insert(id.into(), serde_json::from_value(original).unwrap());
            }
            Ok(())
        })
        .unwrap();
}

fn data(result: Value) -> Value {
    assert!(result.get("error").is_none(), "{result}");
    let payload: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["success"], true, "{payload}");
    payload["data"].clone()
}

fn public_tool(name: &str, arguments: Value) -> Value {
    call(json!({"jsonrpc":"2.0","id":715,"method":"tools/call",
        "params":{"name":name,"arguments":arguments}}))
}

fn pending_dispatch(task: &str, id: &str) -> Value {
    let status = data(public_tool(
        "browser_control",
        json!({"taskId":task,"operation":"status"}),
    ));
    let briefing = data(public_tool(
        "browser_command",
        json!({"taskId":task,"action":"task_briefing"}),
    ));
    assert_eq!(status["taskId"], task);
    assert_eq!(briefing["taskId"], task);
    for field in [
        "owner",
        "epoch",
        "pendingOutcomeCount",
        "pendingOutcomes",
        "outcomesTruncated",
    ] {
        assert_eq!(
            status["control"][field], briefing["control"][field],
            "{field}"
        );
    }
    assert_eq!(briefing["control"]["owner"], "agent");
    assert_eq!(briefing["control"]["outcomesTruncated"], false);
    briefing["control"]["pendingOutcomes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requestId"] == id)
        .unwrap()
        .clone()
}

fn operation_readback(task: &str, id: &str) -> Value {
    let readback = data(public_tool(
        "browser_command",
        json!({"taskId":task,
        "action":"task_operation","params":{"requestId":id}}),
    ));
    assert_eq!(readback["liveObservation"], "not_performed");
    assert_eq!(readback["operation"]["retryAllowed"], false);
    assert_eq!(readback["operation"]["effectStatus"], "uncertain");
    assert_eq!(readback["operation"]["siteOutcome"], "unverified");
    readback["operation"].clone()
}

#[test]
fn receipt715_public_independent_target_recovers_while_peer_checkbox_stays_unmatched() {
    let f = fixture();
    shared_task_receipts("check");
    let peer_dispatch = control::admit("browser", "check", "peer-check")
        .unwrap()
        .unwrap();
    assert_eq!(
        pending_dispatch("task", "peer-check")["dispatchScope"],
        json!({"kind":"browser"})
    );
    peer_dispatch.finish(false).unwrap();
    let mut store = BrowserSessionSqliteStore::default_sqlite().unwrap();
    for completed in [None, Some(2)] {
        store
            .mutate_session_state(|state| {
                state
                    .task_operations
                    .get_mut("peer")
                    .unwrap()
                    .get_mut("peer-check")
                    .unwrap()
                    .completed_at_ms = completed;
                Ok(())
            })
            .unwrap();
        if completed.is_none() {
            assert_eq!(
                pending_dispatch("task", "peer-check")["dispatchScope"],
                json!({"kind":"browser"})
            );
        }
    }
    let original = operation_readback("task", "original");
    let peer = operation_readback("peer", "peer-check");
    let proof = pending_dispatch("task", "peer-check");
    assert_eq!(
        proof,
        json!({"requestId":"peer-check","state":"uncertain_no_replay",
        "dispatchScope":{"kind":"other_target","proof":"terminal_checkbox_dispatch",
        "tabId":"tab","targetId":"target","processPid":f.child.id()}})
    );
    assert_eq!(
        pending_dispatch("peer", "peer-check")["dispatchScope"],
        json!({"kind":"browser"})
    );
    let cli =
        crate::mcp::mcp_command_response(&["mcp".into(), "task-briefing".into(), "task".into()])
            .unwrap();
    assert!(cli["data"]["control"]["pendingOutcomes"]
        .as_array()
        .unwrap()
        .contains(&proof));
    assert!(f.commands.lock().unwrap().is_empty());

    // The requested task makes actual recovery progress through an exact
    // fresh observation. The unmatched peer checkbox stays in the journal.
    let recovered = data(call(request()));
    assert_eq!(recovered["control"]["owner"], "agent");
    assert_eq!(recovered["control"]["pendingOutcomeCount"], 1);
    assert_eq!(pending_dispatch("task", "peer-check"), proof);
    let control = read_control();
    assert_eq!(
        control["flights"]["original"],
        "observed_uncertain_no_replay"
    );
    assert_eq!(control["flights"]["peer-check"], "uncertain_no_replay");
    assert_eq!(control["audit"].as_array().unwrap().len(), 1);
    assert_eq!(operation_readback("task", "original"), original);
    assert_eq!(operation_readback("peer", "peer-check"), peer);

    let replay = call(request());
    assert!(
        replay
            .to_string()
            .contains("browser_control_outcome_already_observed"),
        "{replay}"
    );
    let commands = f.commands.lock().unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["action"], "url");
    assert_eq!(commands[0]["sessionId"], "task");
    assert_eq!(commands[0]["targetId"], "target");
}

#[test]
fn receipt715_public_unknown_submission_holds_peers_and_recovers_exact_original_after_exit() {
    let f = fixture();
    shared_task_receipts("native_input");
    let absent_owner = read_control();
    let mut active_owner = absent_owner.clone();
    let crate::process_identity::ProcessObservation::Observed(owner) =
        crate::process_identity::observe_process(std::process::id())
    else {
        panic!("fixture dispatcher");
    };
    active_owner["owners"]["original"] = json!([owner.pid, owner.start_token]);
    let path = control::path("browser").unwrap();
    std::fs::write(&path, active_owner.to_string()).unwrap();
    let original = operation_readback("task", "original");

    assert_eq!(
        pending_dispatch("peer", "original")["dispatchScope"],
        json!({"kind":"browser"})
    );
    let held = call(request());
    assert!(
        held.to_string()
            .contains("browser_control_dispatch_still_in_flight"),
        "{held}"
    );
    assert_eq!(read_control(), active_owner);
    assert!(f.commands.lock().unwrap().is_empty());

    // Positive dispatcher exit affects control recovery, not the site's result.
    std::fs::write(&path, absent_owner.to_string()).unwrap();
    let mut peer_request = request();
    peer_request["params"]["arguments"]["taskId"] = json!("peer");
    let held = call(peer_request);
    assert!(
        held.to_string()
            .contains("browser_control_original_operation_scope_changed"),
        "{held}"
    );
    assert_eq!(read_control(), absent_owner);
    assert!(f.commands.lock().unwrap().is_empty());

    let recovered = data(call(request()));
    assert_eq!(recovered["control"]["pendingOutcomeCount"], 0);
    assert_eq!(recovered["control"]["owner"], "agent");
    assert_eq!(
        read_control()["flights"]["original"],
        "observed_uncertain_no_replay"
    );
    assert_eq!(operation_readback("task", "original"), original);
    let commands = f.commands.lock().unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["action"], "url");
    assert_eq!(commands[0]["targetId"], "target");
}

#[test]
fn standalone_handoff_public_return_observes_same_target_before_resuming() {
    let f = held_standalone_fixture();
    let result = call(
        json!({"jsonrpc":"2.0","id":631,"method":"tools/call","params":{"name":"browser_control","arguments":{"taskId":"task","operation":"return","expectedEpoch":1,"actor":"fixture-owner","reason":"Owner requests view-only and continued automation"}}}),
    );
    assert!(result.get("error").is_none(), "{result}");
    let status: Value =
        serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["data"]["control"]["owner"], "agent");
    assert_eq!(status["data"]["control"]["pauseReads"], false);
    assert_eq!(status["data"]["control"]["epoch"], 2);
    let commands = f.commands.lock().unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["action"], "url");
    assert_eq!(commands[0]["sessionId"], "task");
    assert_eq!(commands[0]["targetId"], "target");
}

fn held_standalone_fixture() -> Fixture {
    let f = fixture();
    std::fs::write(control::path("browser").unwrap(), json!({"epoch":0,"human":false,"pauseReads":false,"awaitingObservation":false,"actor":"fixture","reason":"initial","flights":{},"owners":{},"audit":[]}).to_string()).unwrap();
    control::takeover_fixture("browser");
    // Standalone return must prepare provenance that takeover could not retain.
    #[cfg(unix)]
    std::fs::remove_file(
        control::path("browser")
            .unwrap()
            .with_extension("return-key"),
    )
    .unwrap();
    control::begin_handoff("browser", "invitation", &"a".repeat(64)).unwrap();
    f
}
fn standalone_return_request() -> Value {
    json!({"jsonrpc":"2.0","id":631,"method":"tools/call","params":{"name":"browser_control","arguments":{"taskId":"task","operation":"return","expectedEpoch":1,"actor":"fixture-owner","reason":"Owner requests view-only and continued automation"}}})
}
#[test]
fn standalone_handoff_public_failed_observation_keeps_human_hold() {
    for response in [
        json!({"url":"https://example.test/retained","urlObserved":false}),
        json!({"mode":"cdp_free"}),
        json!({"url":"https://example.test/other","targetId":"other"}),
    ] {
        let f = held_standalone_fixture();
        let before = read_control();
        *f.response.lock().unwrap() = json!({"success":true,"data":response});
        let result = call(standalone_return_request());
        assert!(
            result
                .to_string()
                .contains("browser_control_fresh_target_observation_required"),
            "{result}"
        );
        assert_eq!(read_control(), before);
        assert_eq!(f.commands.lock().unwrap().len(), 1);
    }
}
#[test]
fn standalone_handoff_public_return_rechecks_process_target_and_epoch() {
    for (change, expected) in [
        ("target", "browser_control_observation_target_changed"),
        ("process", "browser_control_original_process_changed"),
        ("epoch", "browser_control_epoch_changed"),
    ] {
        let f = held_standalone_fixture();
        *f.publication.lock().unwrap() = Some(change);
        let result = call(standalone_return_request());
        assert!(result.to_string().contains(expected), "{change}: {result}");
        let retained = read_control();
        assert_eq!(retained["human"], true);
        assert_eq!(retained["pauseReads"], true);
        assert!(!retained["audit"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["operation"] == "return"));
        assert_eq!(f.commands.lock().unwrap().len(), 1);
    }
}
#[test]
fn standalone_handoff_cli_return_and_mcp_status_share_one_release() {
    let f = held_standalone_fixture();
    let result = cli(&[
        "mcp".into(),
        "host-control".into(),
        "task".into(),
        "return".into(),
        "1".into(),
        "fixture-owner".into(),
        "Continue after assistance".into(),
    ])
    .unwrap();
    assert_eq!(result["data"]["control"]["owner"], "agent");
    let status = call(
        json!({"jsonrpc":"2.0","id":632,"method":"tools/call","params":{"name":"browser_control","arguments":{"taskId":"task","operation":"status"}}}),
    );
    let status: Value =
        serde_json::from_str(status["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(status["data"]["control"]["epoch"], 2);
    assert_eq!(status["data"]["control"]["owner"], "agent");
    let duplicate = call(standalone_return_request());
    assert!(duplicate
        .to_string()
        .contains("browser_control_epoch_changed"));
    assert_eq!(f.commands.lock().unwrap().len(), 1);
}
