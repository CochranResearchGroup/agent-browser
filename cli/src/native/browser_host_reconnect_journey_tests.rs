//! Hosted Native reconnect through the public MCP facade with a synthetic desktop.
use super::{tests, *};
use crate::{
    native::{
        browser_native_control::{self, NativeOwner},
        browser_session_store::BrowserSessionSqliteStore,
        browser_task_operations,
    },
    process_identity::{observe_process, ProcessObservation},
};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
    thread,
};

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Endpoint {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn endpoint(mut execute: impl FnMut(&Value) -> Result<Value, String> + Send + 'static) -> Endpoint {
    let listener = UnixListener::bind(crate::connection::get_socket_path("fixture")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let socket_dir = std::env::var_os("AGENT_BROWSER_SOCKET_DIR").unwrap();
    let key = crate::runtime_host::endpoint_key("fixture");
    for (extension, value) in [
        ("pid", std::process::id().to_string()),
        ("version", env!("CARGO_PKG_VERSION").into()),
    ] {
        std::fs::write(
            std::path::Path::new(&socket_dir).join(format!("{key}.{extension}")),
            value,
        )
        .unwrap();
    }
    crate::connection::write_daemon_auth_token("fixture", "synthetic-journey-token").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let worker = thread::spawn(move || {
        while !stopped.load(SeqCst) {
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("fixture transport: {error}"),
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut line = String::new();
            if BufReader::new(&socket).read_line(&mut line).unwrap() == 0 {
                continue;
            }
            let command: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(command["_agentBrowserAuthToken"], "synthetic-journey-token");
            let reply = match execute(&command) {
                Ok(data) => json!({"id":command["id"],"success":true,"data":data}),
                Err(error) => json!({"id":command["id"],"success":false,"error":error}),
            };
            writeln!(socket, "{reply}").unwrap();
        }
    });
    Endpoint {
        stop,
        worker: Some(worker),
    }
}

struct DesktopOwner {
    original: RecordedProcessIdentity,
    input_count: Arc<AtomicUsize>,
}

impl NativeOwner for DesktopOwner {
    fn request(&mut self, operation: &str, body: &Value) -> Result<Value, String> {
        let mut identity = self.original.start_token.splitn(3, ':');
        assert_eq!(identity.next(), Some("linux"));
        let boot = identity.next().unwrap();
        let start = identity.next().unwrap();
        let process = json!({"pid":self.original.pid,"executable":self.original.executable_path,
            "boot_id":boot,"start_token":start});
        assert_eq!(body["desktopId"], "desktop");
        assert_eq!(body["expectedGeneration"], 1);
        match operation {
            "observe" => Ok(json!({"desktopId":"desktop","generation":1,
                "windows":{"windows":[{"id":5,"pid":self.original.pid,"active":true,
                    "x":0,"y":0,"width":400,"height":300,"processIdentity":process}]},
                "geometry":{"current":{"width":800,"height":600}}})),
            "input" => {
                assert_eq!(body["expectedProcessIdentity"], process);
                assert_eq!(body["windowId"], 5);
                assert_eq!(body["controlEpoch"], 11);
                assert_eq!(body["actions"], json!([{"kind":"move","x":1,"y":1}]));
                self.input_count.fetch_add(1, SeqCst);
                Ok(json!({"delivery":"dispatched"}))
            }
            _ => panic!("unexpected Native operation {operation}"),
        }
    }
}

fn call(facade: &str, tool: &str, arguments: Value) -> Value {
    crate::mcp::handle_jsonrpc_line(
        &json!({"jsonrpc":"2.0","id":720,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}})
        .to_string(),
        facade,
    )
    .unwrap()
}

fn data(result: Value) -> Value {
    let payload: Value = serde_json::from_str(
        result["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{result}")),
    )
    .unwrap();
    assert_eq!(payload["success"], true, "{payload}");
    payload["data"].clone()
}

fn refusal(result: Value, code: &str) {
    assert!(result.to_string().contains(code), "{result}");
    assert!(
        result["error"].is_object() || result["result"]["isError"] == true,
        "{result}"
    );
}

#[test]
fn auth720_public_hosted_native_reconnect_reconciles_the_original_before_input() {
    tests::fixture(|mut state, catalog, browser_id| {
        let browser_id = browser_id.to_owned();
        let path = std::path::Path::new(&catalog.profiles["profile"].user_data_dir)
            .with_file_name("chrome");
        std::fs::copy("/bin/sleep", &path).unwrap();
        let browser = OwnedChild(Command::new(&path).arg("120").spawn().unwrap());
        let ProcessObservation::Observed(process) = observe_process(browser.0.id()) else {
            panic!("fixture browser identity");
        };
        let original = RecordedProcessIdentity {
            pid: process.pid,
            start_token: process.start_token.unwrap(),
            executable_path: process.executable_path,
            browser_family: process.browser_family,
        };
        let retained = state.browsers.get_mut(&browser_id).unwrap();
        retained.pid = original.pid;
        state.shared_browser_ids.insert(browser_id.clone());
        state.adopted_browser_process_identities.insert(
            browser_id.clone(),
            serde_json::from_value(
                json!({"profileId":"profile","cdpEndpoint":retained.cdp_endpoint,
                "process":original}),
            )
            .unwrap(),
        );
        state
            .hosted_continuity
            .entry("task".into())
            .or_default()
            .loss_policy = BrowserHostedLossPolicy::Reopen;
        state
            .task_operations
            .entry("task".into())
            .or_default()
            .insert(
                "original".into(),
                serde_json::from_value(
                    json!({"requestId":"original","taskId":"task","profileId":"profile",
                "browserId":browser_id,"tabId":"tab","targetId":"target","processPid":original.pid,
                "processIdentity":original,"controlEpoch":2,"action":"native_input",
                "fingerprint":"a".repeat(64),"state":"uncertain","createdAtMs":1,
                "completedAtMs":null,"evidenceReferences":{}}),
                )
                .unwrap(),
            );
        let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        store.save_session_state(&state).unwrap();
        let dispatcher = OwnedChild(Command::new("/bin/sleep").arg("120").spawn().unwrap());
        let ProcessObservation::Observed(dispatcher_identity) = observe_process(dispatcher.0.id())
        else {
            panic!("fixture dispatcher identity");
        };
        let dispatcher_start = dispatcher_identity.start_token.unwrap();
        std::fs::write(
            browser_host_control::path(&browser_id).unwrap(),
            json!({"epoch":2,"human":false,"pauseReads":false,"awaitingObservation":true,
                "actor":"fixture","reason":"Awaiting original observation after lost acknowledgement",
                "flights":{"original":"uncertain_in_flight"},
                "owners":{"original":[dispatcher_identity.pid,dispatcher_start]},"audit":[]})
            .to_string(),
        )
        .unwrap();

        let view_generation = Arc::new(AtomicU64::new(1));
        let fresh_target = Arc::new(AtomicBool::new(false));
        let input_count = Arc::new(AtomicUsize::new(0));
        let mut owner = DesktopOwner {
            original: original.clone(),
            input_count: input_count.clone(),
        };
        let observed_generation = view_generation.clone();
        let same_target = fresh_target.clone();
        let id_for_transport = browser_id.clone();
        let mut effects = tests::effects(true);
        let _endpoint = endpoint(move |command| {
            let store = BrowserSessionSqliteStore::default_sqlite()?;
            let mut current = store.load_session_state()?;
            if command["action"] == "browser_session_reconnect" {
                return execute_with_observer(
                    &mut current,
                    &catalog,
                    &mut effects,
                    command,
                    &mut |before, after, _| {
                        assert_eq!(store.load_session_state()?, *before);
                        store.save_session_state(after)
                    },
                    &mut |pid| {
                        assert_eq!(pid, original.pid);
                        Ok(RemoteViewFixedDesktop {
                            desktop_id: "desktop".into(),
                            generation: observed_generation.load(SeqCst),
                            friendly_route_label: "Native fixture".into(),
                        })
                    },
                );
            }
            browser_task_operations::check_expected(&current, command)?;
            browser_host_control::guarded(&id_for_transport, command, || {
                assert_eq!(command["sessionId"], "task");
                match command["action"].as_str() {
                    Some("url") => {
                        assert_eq!(command["retainedTaskOnly"], true);
                        assert_eq!(command["targetId"], "target");
                        assert_eq!(command["retainedTaskContext"]["processPid"], original.pid);
                        let target = if same_target.load(SeqCst) {
                            "target"
                        } else {
                            "replacement"
                        };
                        Ok(
                            json!({"url":"https://fixture.test/continue","urlObserved":true,"targetId":target}),
                        )
                    }
                    Some("native_input") => browser_native_control::execute(
                        &original,
                        &RemoteViewApplicationTarget {
                            assignment_id: "assignment".into(),
                            registration_id: "fixture".into(),
                            desktop_id: "desktop".into(),
                            lifecycle_generation: 1,
                            viewing_desktop_id: "desktop".into(),
                            viewing_generation: 1,
                        },
                        command,
                        &mut owner,
                    ),
                    _ => panic!("unexpected browser dispatch: {command}"),
                }
            })
        });

        let lifecycle = |facade: &str, operation: &str, revision: u64, desktop: Value| {
            let mut arguments = json!({"taskId":"task","operation":operation,
                "requestId":format!("{operation}-{revision}"),"expectedRevision":revision});
            if !desktop.is_null() {
                arguments["desktop"] = desktop;
            }
            call(facade, "browser_reconnect", arguments)
        };
        let readback = || {
            data(call(
                "fresh-facade",
                "browser_command",
                json!({"taskId":"task","action":"task_operation","params":{"requestId":"original"}}),
            ))
        };
        let native_input = || {
            call(
                "fresh-facade",
                "browser_command",
                json!({"taskId":"task","action":"native_input","requestId":"continue-after-reconcile",
                "params":{"actions":[{"kind":"move","x":1,"y":1}],"controlEpoch":11}}),
            )
        };
        let reconcile = || {
            call(
                "fresh-facade",
                "browser_control",
                json!({"taskId":"task","operation":"reconcile","expectedEpoch":2,
                "requestId":"original","actor":"fixture-owner","reason":"Observe exact retained target after helper loss"}),
            )
        };

        let disconnected = data(lifecycle("original-facade", "disconnect", 0, Value::Null));
        assert_eq!(disconnected["reconnect"]["state"], "disconnected");
        assert_eq!(disconnected["reconnect"]["retained"], true);
        let old_operation = readback()["operation"].clone();
        assert_eq!(old_operation["effectStatus"], "uncertain");
        assert_eq!(old_operation["siteOutcome"], "unverified");
        assert_eq!(old_operation["retryAllowed"], false);

        view_generation.store(2, SeqCst);
        let changed = data(lifecycle("fresh-facade", "reconnect", 1, Value::Null));
        assert_eq!(changed["reconnect"]["state"], "rebind_required");
        assert_eq!(changed["reconnect"]["observedDesktop"]["generation"], 2);
        refusal(native_input(), "browser_reconnect_required");
        refusal(
            lifecycle("fresh-facade", "reopen", 2, Value::Null),
            "browser_reconnect_control_or_pending_effect_blocks_reopen",
        );
        refusal(
            lifecycle(
                "fresh-facade",
                "rebind",
                2,
                json!({"desktopId":"desktop","generation":2}),
            ),
            "browser_reconnect_managed_rebind_capability_unavailable",
        );
        assert_eq!(readback()["operation"], old_operation);
        assert_eq!(input_count.load(SeqCst), 0);

        view_generation.store(1, SeqCst);
        let reconnected = data(lifecycle("fresh-facade", "reconnect", 2, Value::Null));
        assert_eq!(reconnected["reconnect"]["state"], "connected");
        assert_eq!(reconnected["reconnect"]["disconnectHold"], false);
        for field in ["taskId", "browserId", "profileId", "tabId", "desktop"] {
            assert_eq!(
                reconnected["host"][field], disconnected["host"][field],
                "{field}"
            );
        }
        refusal(native_input(), "browser_control_fresh_observation_required");
        refusal(reconcile(), "browser_control_dispatch_still_in_flight");
        drop(dispatcher);
        refusal(
            reconcile(),
            "browser_control_fresh_target_observation_required",
        );
        assert_eq!(input_count.load(SeqCst), 0);
        fresh_target.store(true, SeqCst);
        let reconciled = data(reconcile());
        assert_eq!(reconciled["control"]["owner"], "agent");
        assert_eq!(reconciled["control"]["epoch"], 2);
        assert_eq!(reconciled["control"]["pendingOutcomeCount"], 0);
        assert_eq!(readback()["operation"], old_operation);
        assert_eq!(data(native_input())["delivery"], "dispatched");
        assert_eq!(input_count.load(SeqCst), 1);
        assert_eq!(readback()["operation"], old_operation);
    });
}
