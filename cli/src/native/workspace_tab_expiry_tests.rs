//! Run under xvfb-run with a disposable HOME. Remote View allocation is a
//! fixture; the workspace launcher, restarted owner, rail and Chrome are real.
use super::*;
use crate::connection::stable_time;
use crate::native::browser_session_runtime::{
    BrowserManagerRuntime, BrowserManagerRuntimeConfig, BrowserSessionEffectAdapter,
};
use serde_json::json;
use sha2::Digest;

#[test]
#[ignore = "requires an isolated Xvfb display and an installed Chrome executable"]
fn workspace_tab_expiry_restarts_owner_and_closes_only_expired_chrome_tabs() {
    physical_workspace_expiry(false);
}

#[test]
#[ignore = "requires an isolated Xvfb, D-Bus, openbox and the native accessibility owner fixture"]
fn workspace_native_tab_expiry_restarts_owner_and_preserves_human_tabs() {
    physical_workspace_expiry(true);
}

fn physical_workspace_expiry(native: bool) {
    let sandbox = Fixture::new();
    let environment = crate::test_utils::EnvGuard::new(&[
        "HOME",
        "AGENT_BROWSER_HOME",
        "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
    ]);
    environment.set("HOME", sandbox.root.to_str().unwrap());
    environment.set(
        "AGENT_BROWSER_HOME",
        sandbox.root.join(".agent-browser").to_str().unwrap(),
    );
    environment.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
    let service = sandbox.root.join(".agent-browser/service");
    std::fs::create_dir_all(&service).unwrap();
    let fixture = Fixture::with_root(service, true);
    let time = Rc::new(Cell::new(10_000));
    let clock = time.clone();
    let _clock =
        stable_time::Fixture::observe_with(move || Ok(stable_time::fixture_stamp(clock.get())));
    let executable = std::env::var("AGENT_BROWSER_EXECUTABLE_PATH")
        .unwrap_or_else(|_| "/opt/google/chrome/chrome".into());
    let selection = json!({"executablePath":executable, "expectedSha256":format!("{:x}", sha2::Sha256::digest(std::fs::read(&executable).unwrap()))});
    let provider = Rc::new(RefCell::new(Provider {
        launch_display: Some((
            std::env::var("DISPLAY").unwrap(),
            std::env::var("XAUTHORITY").unwrap(),
        )),
        launch_dbus: std::env::var("DBUS_SESSION_BUS_ADDRESS").ok(),
        ..Provider::default()
    }));
    let new_host = || {
        let runtime = BrowserManagerRuntime::start(BrowserManagerRuntimeConfig {
            executable_path: Some(executable.clone()),
            ..Default::default()
        })
        .unwrap();
        let effects = RemoteViewSessionEffects::new(
            BrowserSessionEffectAdapter::new(runtime),
            adapter(&fixture, provider.clone()),
            fixture.store(false),
            Vec::new(),
            || uuid::Uuid::new_v4().to_string(),
        )
        .unwrap()
        .with_pool(RemoteViewSessionPool {
            name: "main".into(),
            desired_desktops: 1,
        })
        .unwrap()
        .with_view_clock(|| 2001);
        BrowserSessionHost::load(
            fixture.store(false),
            effects,
            &fixture.root.join("unused.json"),
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 30_000,
                remote_view_desktops: Vec::new(),
                default_disposable_policy: Some(BrowserDisposableProfilePolicy {
                    id: "default".into(),
                    user_data_root: fixture
                        .root
                        .join("disposable")
                        .to_string_lossy()
                        .into_owned(),
                    cleanup_delay_ms: 300_000,
                    maximum_retained_profiles: 20,
                    maximum_total_bytes: 1 << 30,
                }),
                exact_url_history_maximum_bytes: 1024,
            },
        )
        .unwrap()
    };
    let intent = |kind: &str| {
        let op = uuid::Uuid::new_v4().to_string();
        json!({"action":"browser_session_workspace_open","operationId":op,"operator":"expiry-test","intent":{"operationId":op,"profileMode":kind,"profileName":"Expiry fixture","mode":"cdp","url":"about:blank","buildSelection":selection}})
    };
    let rail = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(BrowserSessionSqliteStore::default_observed_workspace_status(true))
            .unwrap()["workspace"]["tabs"]
            .clone()
    };
    let mut host = new_host();
    if native {
        let blocked = std::env::var_os("AGENT_BROWSER_NATIVE_TAB_FIXTURE_BLOCK_FILE")
            .map(std::path::PathBuf::from)
            .expect("native owner fixture");
        let launch = || {
            let mut request = intent("disposable");
            request["intent"]["mode"] = json!("cdp_free");
            request
        };
        let open = host.handle_command(&launch());
        assert_eq!(open["success"], true, "{open}");
        let opened = &open["data"];
        let tab = opened["tabId"].as_str().unwrap();
        let browser = host.state().browsers[opened["browserId"].as_str().unwrap()].clone();
        assert!(browser.cdp_endpoint.is_empty());
        let args = std::fs::read(format!("/proc/{}/cmdline", browser.pid)).unwrap();
        assert!(!String::from_utf8_lossy(&args).contains("--remote-debugging"));
        assert!(!String::from_utf8_lossy(&args).contains("--force-renderer-accessibility"));
        provider.borrow_mut().window_pid = Some(browser.pid);
        host.reap_current().unwrap();
        let bindings = || {
            let db = rusqlite::Connection::open(
                BrowserSessionSqliteStore::default_sqlite_path().unwrap(),
            )
            .unwrap();
            db.query_row(
                "SELECT count(*) FROM state_documents WHERE kind=?1",
                [format!("native-bootstrap-tab:{}", browser.profile_id)],
                |row| row.get::<_, u32>(0),
            )
            .unwrap()
        };
        for _ in 0..100 {
            if bindings() == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100))
        }
        assert_eq!(
            bindings(),
            1,
            "the native tab strip must be bound independently of the foreground open"
        );
        let xdo = |args: &[&str]| {
            let out = std::process::Command::new("xdotool")
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "xdotool: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let original_pid = browser.pid.to_string();
        let window = xdo(&[
            "search",
            "--onlyvisible",
            "--pid",
            &original_pid,
            "--class",
            "google-chrome",
        ]);
        xdo(&["windowactivate", "--sync", &window]);
        xdo(&["key", "ctrl+t"]);
        let strip = || {
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/native/browser_session_runtime/chromium_tab_strip.py");
            let out = std::process::Command::new("/usr/bin/python3")
                .arg("-I")
                .arg(&source)
                .args([original_pid.as_str(), "observe"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["tabs"]
                .as_array()
                .unwrap()
                .clone()
        };
        let native_tabs = strip();
        assert_eq!(native_tabs.len(), 2);
        drop(host);
        let mut host = new_host();
        time.set(40_000);
        std::fs::write(&blocked, b"blocked").unwrap();
        let held = host.reap_current().unwrap();
        assert!(held.expired_tab_ids.is_empty(), "{held:?}");
        assert_eq!(strip(), native_tabs);
        std::fs::remove_file(blocked).unwrap();
        let reaped = host.reap_current().unwrap();
        assert!(
            reaped.expired_tab_ids.iter().any(|id| id == tab),
            "{reaped:?}"
        );
        assert!(rail().get(tab).is_none());
        // The physical proof stays recoverable if the owner loses its durable
        // publication after closing the native tab while Chrome has siblings.
        assert_eq!(bindings(), 1);
        let survivors = strip();
        assert_eq!(survivors.len(), 1);
        assert!(native_tabs.contains(&survivors[0]));
        assert!(
            xdo(&["getwindowname", &window]).contains("New Tab"),
            "human sibling must remain active"
        );
        xdo(&["key", "ctrl+w"]);
        for _ in 0..60 {
            if !crate::process_identity::process_exists(browser.pid) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!crate::process_identity::process_exists(browser.pid));
        provider.borrow_mut().window_pid = None;
        host.reap_current().unwrap();
        let last = host.handle_command(&launch());
        assert_eq!(last["success"], true, "{last}");
        let last = &last["data"];
        let last_browser = host.state().browsers[last["browserId"].as_str().unwrap()].clone();
        provider.borrow_mut().window_pid = Some(last_browser.pid);
        host.reap_current().unwrap();
        let db =
            rusqlite::Connection::open(BrowserSessionSqliteStore::default_sqlite_path().unwrap())
                .unwrap();
        for _ in 0..100 {
            let count: u32 = db
                .query_row(
                    "SELECT count(*) FROM state_documents WHERE kind=?1",
                    [format!("native-bootstrap-tab:{}", last_browser.profile_id)],
                    |row| row.get(0),
                )
                .unwrap();
            if count == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        time.set(70_000);
        let reaped = host.reap_current().unwrap();
        assert!(
            reaped
                .expired_tab_ids
                .iter()
                .any(|id| id == last["tabId"].as_str().unwrap()),
            "{reaped:?}"
        );
        assert!(
            !crate::process_identity::process_exists(last_browser.pid),
            "sole native tab must exit Chrome"
        );
        return;
    }
    let first = host.handle_command(&intent("persistent"));
    assert_eq!(first["success"], true, "{first}");
    let first = &first["data"];
    let browser = host.state().browsers[first["browserId"].as_str().unwrap()].clone();
    provider.borrow_mut().window_pid = Some(browser.pid);
    let mut other = intent("existing");
    other["intent"]["profileId"] = first["profileId"].clone();
    other["intent"]["leaveOpen"] = false.into();
    host.reap_current().unwrap();
    time.set(15_000);
    let second = host.handle_command(&other);
    assert_eq!(second["success"], true, "{second}");
    let second = &second["data"];
    assert_eq!(first["browserId"], second["browserId"]);
    let a = first["tabId"].as_str().unwrap();
    let b = second["tabId"].as_str().unwrap();
    assert_ne!(a, b);
    host.reap_current().unwrap();
    assert!(rail().get(a).is_some() && rail().get(b).is_some());
    drop(host);
    let mut host = new_host();
    time.set(25_000);
    let action=host.execute_managed_command(second["sessionName"].as_str().unwrap(), &json!({"action":"navigate","sessionId":second["taskId"],"profileId":second["profileId"],"url":"data:text/html,<title>live sibling</title>"})).unwrap().unwrap();
    assert_eq!(action["success"], true, "{action}");
    host.reap_current().unwrap();
    assert_eq!(
        host.state().tab_inactivity_window_ms(a, 30_000),
        Some((10_000, 40_000))
    );
    assert_eq!(
        host.state().tab_inactivity_window_ms(b, 30_000),
        Some((25_000, 55_000))
    );
    let first_target = host.state().tabs[a].target_id.clone();
    let sibling_target = host.state().tabs[b].target_id.clone();
    let targets = || {
        let endpoint = reqwest::Url::parse(&browser.cdp_endpoint).unwrap();
        let url = format!("http://127.0.0.1:{}/json/list", endpoint.port().unwrap());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let rows: Vec<Value> = reqwest::get(url).await.unwrap().json().await.unwrap();
                rows.into_iter()
                    .filter(|row| row["type"] == "page")
                    .map(|row| row["id"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
    };
    let physical = targets();
    assert_eq!(
        physical.len(),
        2,
        "untracked physical startup page: {physical:?}"
    );
    assert!(physical.contains(&first_target) && physical.contains(&sibling_target));
    let _ = rail();
    time.set(40_000);
    let reaped = host.reap_current().unwrap();
    assert!(
        reaped.expired_tab_ids.iter().any(|id| id == a),
        "{reaped:?}"
    );
    let rows = rail();
    assert!(rows.get(a).is_none() && rows.get(b).is_some());
    let physical = targets();
    assert!(!physical.contains(&first_target) && physical.contains(&sibling_target));
    let title = host
        .execute_managed_command(
            second["sessionName"].as_str().unwrap(),
            &json!({"action":"title","sessionId":second["taskId"],"profileId":second["profileId"]}),
        )
        .unwrap()
        .unwrap();
    assert_eq!(title["data"]["title"], "live sibling", "{title}");
    host.reap_current().unwrap();
    let (_, deadline) = host.state().tab_inactivity_window_ms(b, 30_000).unwrap();
    time.set(deadline);
    let reaped = host.reap_current().unwrap();
    assert!(
        reaped.expired_tab_ids.iter().any(|id| id == b),
        "{reaped:?}"
    );
    assert!(rail().get(b).is_none());
    // Target.closeTarget is acknowledged before Chrome has finished its
    // own asynchronous shutdown. Observe the original PID and then run the
    // next maintenance pass so a closing WebSocket cannot stand in for exit.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while crate::process_identity::process_exists(browser.pid) && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        !crate::process_identity::process_exists(browser.pid),
        "last-tab retirement: {reaped:?}"
    );
    let settled = host.reap_current().unwrap();
    assert!(
        !settled.deferred_browser_errors.contains_key(&browser.id),
        "{settled:?}"
    );

    provider.borrow_mut().window_pid = None;
    let mut held = intent("disposable");
    held["intent"]["leaveOpen"] = true.into();
    let held = host.handle_command(&held);
    assert_eq!(held["success"], true, "{held}");
    host.reap_current().unwrap();
    drop(host);
    let mut host = new_host();
    time.set(deadline + 90_000);
    host.reap_current().unwrap();
    assert!(rail()
        .get(held["data"]["tabId"].as_str().unwrap())
        .is_some());
    let closed=host.handle_command(&json!({"action":"browser_session_close","sessionId":held["data"]["taskId"],"leaveOpen":false}));
    assert_eq!(closed["success"], true, "{closed}");
}
