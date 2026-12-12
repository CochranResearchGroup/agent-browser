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
