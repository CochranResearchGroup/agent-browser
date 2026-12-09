//! Bounded read-only presence and display metadata for the managed inventory.
//! Remote View owns desktop application observation; the browser owner joins
//! exact process and CDP targets. No launch, recovery, activation or state writes.

use agent_browser_service_model::{
    BrowserSessionState, ManagedBrowserInstance, RemoteViewApplicationWindows,
};
use futures_util::{stream, StreamExt};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[derive(Default)]
enum Observation {
    Absent,
    #[default]
    Unknown,
    Live {
        targets: Value,
        processes: BTreeSet<u32>,
    },
}

async fn targets(browser: &ManagedBrowserInstance) -> Observation {
    use crate::process_identity::{observe_process, ProcessObservation};
    let before = observe_process(browser.pid);
    match before {
        ProcessObservation::Missing => return Observation::Absent,
        ProcessObservation::Failed { .. } => return Observation::Unknown,
        ProcessObservation::Observed(_) => {}
    }
    if browser.cdp_endpoint.is_empty() {
        return match crate::native::browser_session_runtime::manual_browser_is_live(browser) {
            Ok(true) => Observation::Live {
                targets: json!({"targetInfos":[{"targetId":format!("manual-window:{}",browser.id),
                    "type":"manual_window","title":"Manual login"}]}),
                processes: BTreeSet::from([browser.pid]),
            },
            Ok(false) => Observation::Absent,
            Err(_) => Observation::Unknown,
        };
    }
    let read = async {
        let endpoint = reqwest::Url::parse(&browser.cdp_endpoint).ok()?;
        if !matches!(endpoint.scheme(), "ws" | "wss")
            || !matches!(
                endpoint.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]")
            )
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return None;
        }
        let client = agent_browser_cdp::client::CdpClient::connect(&browser.cdp_endpoint)
            .await
            .ok()?;
        let processes = client
            .send_command_no_params("SystemInfo.getProcessInfo", None)
            .await
            .ok()?;
        let processes = processes["processInfo"].as_array()?;
        if !processes.iter().any(|process| {
            process["type"] == "browser" && process["id"].as_u64() == Some(u64::from(browser.pid))
        }) {
            return None;
        }
        let process_ids = processes
            .iter()
            .filter_map(|process| process["id"].as_u64().and_then(|id| u32::try_from(id).ok()))
            .collect();
        let targets = client
            .send_command_no_params("Target.getTargets", None)
            .await
            .ok()?;
        targets["targetInfos"].as_array()?;
        (observe_process(browser.pid) == before).then_some(Observation::Live {
            targets,
            processes: process_ids,
        })
    };
    read.await.unwrap_or_default()
}

/// Chromium publishes tab metadata over HTTP. Matching its browser-scoped
/// debugger URL prevents a recycled port from labeling a different browser.
async fn rail_targets(browser: &ManagedBrowserInstance, client: &reqwest::Client) -> Observation {
    use crate::process_identity::{observe_process, ProcessObservation};
    if browser.cdp_endpoint.is_empty() {
        return targets(browser).await;
    }
    let before = observe_process(browser.pid);
    match before {
        ProcessObservation::Missing => return Observation::Absent,
        ProcessObservation::Failed { .. } => return Observation::Unknown,
        ProcessObservation::Observed(_) => {}
    }
    let read = async {
        let endpoint = reqwest::Url::parse(&browser.cdp_endpoint).ok()?;
        let scheme = match endpoint.scheme() {
            "ws" => "http",
            "wss" => "https",
            _ => return None,
        };
        if !matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        ) || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint
                .path()
                .strip_prefix("/devtools/browser/")?
                .is_empty()
        {
            return None;
        }
        let mut discovery = endpoint.clone();
        discovery.set_scheme(scheme).ok()?;
        discovery.set_query(None);
        discovery.set_fragment(None);
        discovery.set_path("/json/version");
        let version: Value = client
            .get(discovery.clone())
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        let actual = reqwest::Url::parse(version["webSocketDebuggerUrl"].as_str()?).ok()?;
        if actual != endpoint {
            return None;
        }
        discovery.set_path("/json/list");
        let rows: Vec<Value> = client
            .get(discovery)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        let mut pages = Vec::new();
        for row in rows {
            if row["type"].as_str()? == "page" {
                pages.push(json!({"targetId":row["id"].as_str()?, "type":"page","title":row["title"],"url":row["url"]}));
            }
        }
        (observe_process(browser.pid) == before).then_some(Observation::Live {
            targets: json!({"targetInfos":pages}),
            processes: BTreeSet::from([browser.pid]),
        })
    };
    read.await.unwrap_or_default()
}

struct RailSample {
    started: std::time::Instant,
    observed_at_ms: u64,
    browsers: BTreeMap<String, (ManagedBrowserInstance, Observation)>,
    managed_targets: BTreeSet<(String, String)>,
    modes: BTreeMap<String, Value>,
}

#[derive(Default)]
struct RailProbe {
    sample: Option<std::sync::Arc<RailSample>>,
    worker: Option<std::thread::JoinHandle<Option<RailSample>>>,
    offset: usize,
}

/// Only an active dashboard requests samples. A fresh client can render the
/// daemon's indexed rows immediately while a single worker reads live titles.
/// A sample for a previous browser process or desktop cannot enrich its replacement.
pub(super) fn enrich_rail(state: BrowserSessionState, status: &mut Value) {
    let state = std::sync::Arc::new(state);
    static PROBE: std::sync::Mutex<RailProbe> = std::sync::Mutex::new(RailProbe {
        sample: None,
        worker: None,
        offset: 0,
    });
    let sample = PROBE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .snapshot(&state);
    publish_rail_snapshot(&state, status, sample.as_deref());
}

impl RailProbe {
    fn snapshot(
        &mut self,
        state: &std::sync::Arc<BrowserSessionState>,
    ) -> Option<std::sync::Arc<RailSample>> {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            self.sample = self
                .worker
                .take()
                .and_then(|worker| worker.join().ok().flatten())
                .map(std::sync::Arc::new);
        }
        if self.worker.is_none()
            && !state.browsers.is_empty()
            && self
                .sample
                .as_ref()
                .is_none_or(|sample| sample.started.elapsed() >= Duration::from_secs(2))
        {
            let state = state.clone();
            let offset = self.offset;
            self.offset = offset.wrapping_add(4);
            self.worker = std::thread::Builder::new()
                .name("rail-browser-observation".into())
                .spawn(move || RailSample::collect(&state, offset))
                .ok();
        }
        self.sample
            .as_ref()
            .filter(|sample| sample.started.elapsed() < Duration::from_secs(30))
            .cloned()
    }
}

impl RailSample {
    fn collect(state: &BrowserSessionState, offset: usize) -> Option<Self> {
        let started = std::time::Instant::now();
        // This timestamp labels an observation. Process comparisons and freshness
        // use the probe identity and elapsed duration, never a wall-clock deadline.
        let observed_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_millis() as u64)
            .unwrap_or_default();
        let browsers: Vec<_> = state
            .browsers
            .values()
            .filter(|browser| !state.idle_closed_browsers.contains_key(&browser.id))
            .cloned()
            .collect();
        let managed_targets = state
            .tabs
            .values()
            .map(|tab| (tab.browser_id.clone(), tab.target_id.clone()))
            .collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        let mut observed =
            runtime.block_on(collect_browsers(browsers.clone(), offset, Some(&client)));
        let store = super::BrowserSessionSqliteStore::default_sqlite_path()
            .ok()
            .and_then(|path| super::BrowserSessionSqliteStore::open_read_only(&path).ok());
        let mut modes = BTreeMap::new();
        let browsers = browsers
            .into_iter()
            .filter_map(|browser| {
                let observation = observed.remove(&browser.id)?;
                if let Some(store) = &store {
                    modes.insert(browser.id.clone(), store.observed_mode(state, &browser));
                }
                Some((browser.id.clone(), (browser, observation)))
            })
            .collect();
        Some(Self {
            started,
            observed_at_ms,
            browsers,
            managed_targets,
            modes,
        })
    }
}

fn publish_rail_snapshot(
    state: &BrowserSessionState,
    status: &mut Value,
    sample: Option<&RailSample>,
) {
    if let Some(sample) = sample {
        status["workspace"]["observedAtMs"] = json!(sample.observed_at_ms);
    }
    status["workspace"]["observationAgeMs"] =
        json!(sample.map_or(0, |sample| sample.started.elapsed().as_millis() as u64));
    status["workspace"]["observedTabs"] = json!({});
    let empty = BTreeSet::new();
    let sampled_targets = sample.map_or(&empty, |sample| &sample.managed_targets);
    let managed_targets: BTreeSet<_> = state
        .tabs
        .values()
        .map(|tab| (tab.browser_id.as_str(), tab.target_id.as_str()))
        .collect();
    for browser in state.browsers.values() {
        let observed_browser = sample
            .and_then(|sample| sample.browsers.get(&browser.id))
            .filter(|(original, _)| {
                original.pid == browser.pid
                    && original.profile_id == browser.profile_id
                    && original.desktop == browser.desktop
                    && original.cdp_endpoint == browser.cdp_endpoint
            });
        if let Some(mode) = observed_browser.and_then(|_| sample?.modes.get(&browser.id)) {
            status["workspace"]["browsers"][&browser.id]["browserMode"] = mode.clone();
        }
        let observation =
            observed_browser.map_or(&Observation::Unknown, |(_, observation)| observation);
        let presence = match observation {
            _ if state.idle_closed_browsers.contains_key(&browser.id) => "absent",
            Observation::Live { .. } => "live",
            Observation::Absent => "absent",
            Observation::Unknown => "unknown",
        };
        if presence == "live" {
            if let Observation::Live { targets, .. } = observation {
                for page in targets["targetInfos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|target| target["type"] == "page")
                {
                    if let Some(target_id) = page["targetId"].as_str().filter(|id| !id.is_empty()) {
                        if !managed_targets.contains(&(browser.id.as_str(), target_id))
                            && !sampled_targets
                                .contains(&(browser.id.clone(), target_id.to_owned()))
                        {
                            let id = format!("observed:{}:{}", browser.id, target_id);
                            status["workspace"]["observedTabs"][&id] = json!({"id":id,"browserId":browser.id,
                                "targetId":target_id,"title":page["title"].as_str(),"url":page["url"].as_str()});
                        }
                    }
                }
            }
        }
        publish(
            state,
            browser,
            observation,
            presence,
            status,
            Some(sampled_targets),
        );
    }
}

/// Publish fresh descriptive presence without changing TTL, handoffs or custody.
/// Failure and unfinished reads stay unknown. Only a successful exact join makes
/// a tab live; a missing process, target or native window proves display absence.
pub(super) async fn enrich(state: BrowserSessionState, status: &mut Value) {
    let occupied = state
        .tabs
        .values()
        .map(|tab| tab.browser_id.as_str())
        .collect::<BTreeSet<_>>();
    let browsers = state
        .browsers
        .values()
        .filter(|browser| {
            !state.idle_closed_browsers.contains_key(&browser.id)
                && occupied.contains(browser.id.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    let desktops = browsers
        .iter()
        .filter_map(|browser| browser.desktop.clone())
        .map(|desktop| ((desktop.desktop_id.clone(), desktop.generation), desktop))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect::<Vec<_>>();
    let native_started = std::time::Instant::now();
    let mut native =
        super::super::browser_session_remote_view::observe_workspace_desktops(&desktops);
    static CURSOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let offset = CURSOR.fetch_add(4, std::sync::atomic::Ordering::Relaxed);
    let observed = collect_browsers(browsers, offset, None).await;
    // Move past the completed batch, rather than advancing only four slots
    // when a healthy large inventory fits many more probes into the budget.
    CURSOR.fetch_add(
        observed.len().saturating_sub(4),
        std::sync::atomic::Ordering::Relaxed,
    );
    native.age_ms = native
        .age_ms
        .saturating_add(native_started.elapsed().as_millis() as u64);
    if native.age_ms >= 30_000 {
        native.windows.clear();
    }
    if let Some(workspace) = status.get_mut("workspace") {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|time| time.as_millis() as u64)
            .unwrap_or_default();
        workspace["observedAtMs"] =
            json!(native.observed_at_ms.map_or(now_ms, |at| at.min(now_ms)));
        workspace["observationAgeMs"] = json!(native.age_ms);
    }
    for browser in state.browsers.values() {
        let sleeping = state.idle_closed_browsers.contains_key(&browser.id);
        let observation = observed.get(&browser.id).unwrap_or(&Observation::Unknown);
        let presence = if sleeping {
            "absent"
        } else {
            browser_presence(browser, observation, &native.windows)
        };
        publish(&state, browser, observation, presence, status, None);
    }
}

async fn collect_browsers(
    mut browsers: Vec<ManagedBrowserInstance>,
    offset: usize,
    rail_client: Option<&reqwest::Client>,
) -> BTreeMap<String, Observation> {
    if !browsers.is_empty() {
        let count = browsers.len();
        browsers.rotate_left(offset % count);
    }
    let observations = stream::iter(browsers)
        .map(|browser| async move {
            let result = tokio::time::timeout(Duration::from_millis(600), async {
                match rail_client {
                    Some(client) => rail_targets(&browser, client).await,
                    None => targets(&browser).await,
                }
            })
            .await
            .unwrap_or_default();
            (browser.id, result)
        })
        .buffer_unordered(4);
    tokio::pin!(observations);
    let mut result = BTreeMap::new();
    let _ = tokio::time::timeout(Duration::from_millis(800), async {
        while let Some((id, observed)) = observations.next().await {
            result.insert(id, observed);
        }
    })
    .await;
    result
}

fn browser_presence(
    browser: &ManagedBrowserInstance,
    observation: &Observation,
    native: &BTreeMap<(String, u64), Option<RemoteViewApplicationWindows>>,
) -> &'static str {
    let processes = match observation {
        Observation::Absent => return "absent",
        Observation::Unknown => return "unknown",
        Observation::Live { processes, .. } => processes,
    };
    let Some(desktop) = &browser.desktop else {
        return "live";
    };
    match native.get(&(desktop.desktop_id.clone(), desktop.generation)) {
        Some(Some(windows))
            if windows.desktop_id != desktop.desktop_id
                || windows.generation != desktop.generation =>
        {
            "unknown"
        }
        Some(Some(windows))
            if windows
                .windows
                .iter()
                .any(|window| window.pid.is_some_and(|pid| processes.contains(&pid))) =>
        {
            "live"
        }
        Some(Some(windows)) if windows.windows.iter().any(|window| window.pid.is_none()) => {
            "unknown"
        }
        Some(_) => "absent",
        None => "unknown",
    }
}

fn publish(
    state: &BrowserSessionState,
    browser: &ManagedBrowserInstance,
    observation: &Observation,
    presence: &str,
    status: &mut Value,
    sampled_targets: Option<&BTreeSet<(String, String)>>,
) {
    let rail_only = sampled_targets.is_some();
    let Some(published) = status
        .pointer_mut("/workspace/browsers")
        .and_then(|browsers| browsers.get_mut(&browser.id))
    else {
        return;
    };
    if published["id"] != browser.id || published["pid"].as_u64() != Some(u64::from(browser.pid)) {
        return;
    }
    published["presence"] = if rail_only {
        json!({"state": presence})
    } else {
        json!({"state": presence, "source":
            if browser.cdp_endpoint.is_empty() { "remote-view-and-process" }
            else if browser.desktop.is_some() { "remote-view-and-cdp" } else { "cdp" }})
    };
    if browser.cdp_endpoint.is_empty() {
        published["mode"] = json!("manual_login");
    }
    let targets = match observation {
        Observation::Live { targets, .. } => targets["targetInfos"].as_array(),
        _ => None,
    };
    for tab in state
        .tabs
        .values()
        .filter(|tab| tab.browser_id == browser.id)
    {
        if !rail_only
            && state
                .sessions
                .get(&tab.session_id)
                .is_none_or(|session| session.browser_id != browser.id)
        {
            continue;
        }
        let Some(published) = status
            .pointer_mut("/workspace/tabs")
            .and_then(|tabs| tabs.get_mut(&tab.id))
        else {
            continue;
        };
        if published["browserId"] != browser.id
            || published["sessionId"] != tab.session_id
            || published["targetId"] != tab.target_id
        {
            continue;
        }
        let target = targets.and_then(|targets| {
            targets.iter().find(|target| {
                target["targetId"] == tab.target_id
                    && (target["type"] == "page"
                        || (browser.cdp_endpoint.is_empty() && target["type"] == "manual_window"))
            })
        });
        let tab_presence = if rail_only
            && presence == "live"
            && target.is_none()
            && sampled_targets.is_some_and(|targets| {
                !targets.contains(&(browser.id.clone(), tab.target_id.clone()))
            }) {
            "unknown"
        } else if presence == "live" && target.is_none() {
            "absent"
        } else {
            presence
        };
        published["presence"] = json!({"state": tab_presence});
        if let Some(target) = target {
            if let Some(title) = target["title"].as_str() {
                published["title"] = Value::String(title.to_owned());
            }
            if let Some(url) = target["url"].as_str() {
                published["url"] = Value::String(url.to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_browser_service_model::{ManagedBrowserSession, ManagedBrowserTab};
    use serde_json::json;

    #[test]
    fn rail_snapshot_publishes_manual_tabs_and_never_promotes_a_stale_sample() {
        let mut state = BrowserSessionState::default();
        let browser = ManagedBrowserInstance {
            id: "browser".into(),
            profile_id: "profile".into(),
            pid: 42,
            cdp_endpoint: "ws://127.0.0.1:1".into(),
            desktop: None,
            active_session_ids: vec![],
        };
        state.browsers.insert(browser.id.clone(), browser.clone());
        for id in ["owned", "new"] {
            state.tabs.insert(
                id.into(),
                ManagedBrowserTab {
                    id: id.into(),
                    target_id: id.into(),
                    browser_id: browser.id.clone(),
                    session_id: "pending-session".into(),
                    created_at_ms: 1,
                    last_activity_at_ms: 1,
                },
            );
        }
        let sample = RailSample {
            started: std::time::Instant::now(),
            observed_at_ms: 100,
            browsers: BTreeMap::from([(
                browser.id.clone(),
                (
                    browser.clone(),
                    Observation::Live {
                        targets: json!({"targetInfos":[{"targetId":"owned","type":"page","title":"Owner tab"},
                    {"targetId":"hand-opened","type":"page","title":"Manual tab"},
                    {"targetId":"closed","type":"page","title":"Closed"},
                    {"targetId":"internal","type":"worker","title":"Worker"}]}),
                        processes: BTreeSet::from([browser.pid]),
                    },
                ),
            )]),
            modes: BTreeMap::new(),
            managed_targets: BTreeSet::from([
                (browser.id.clone(), "owned".into()),
                (browser.id.clone(), "closed".into()),
            ]),
        };
        let baseline = super::super::workspace_projection(&state, &Default::default()).unwrap();
        let mut status = json!({"workspace":baseline});
        publish_rail_snapshot(&state, &mut status, None);
        assert_eq!(
            status["workspace"]["tabs"]["owned"]["presence"]["state"],
            "unknown"
        );
        assert_eq!(status["workspace"]["observedTabs"], json!({}));
        publish_rail_snapshot(&state, &mut status, Some(&sample));
        assert_eq!(
            status["workspace"]["tabs"]["owned"]["title"], "Owner tab",
            "missing session labels cannot veto a live target"
        );
        assert_eq!(
            status["workspace"]["tabs"]["new"]["presence"]["state"], "unknown",
            "a previous sample cannot close a newly indexed target"
        );
        assert_eq!(
            status["workspace"]["observedTabs"],
            json!({"observed:browser:hand-opened":{
            "id":"observed:browser:hand-opened","browserId":"browser","targetId":"hand-opened","title":"Manual tab","url":null}})
        );
        state.browsers.get_mut("browser").unwrap().pid += 1;
        let mut replaced = json!({"workspace":super::super::workspace_projection(&state, &Default::default()).unwrap()});
        publish_rail_snapshot(&state, &mut replaced, Some(&sample));
        assert_eq!(
            replaced["workspace"]["observedTabs"],
            json!({}),
            "a reused browser ID cannot surface another process's tabs"
        );
    }

    #[tokio::test]
    async fn rail_titles_use_http_discovery_without_attaching_a_debugger() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for same_generation in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!(
                "ws://{}/devtools/browser/owner",
                listener.local_addr().unwrap()
            );
            let published = if same_generation {
                endpoint.clone()
            } else {
                endpoint.replace("/owner", "/replacement")
            };
            let server = tokio::spawn(async move {
                let mut responses =
                    vec![("/json/version", json!({"webSocketDebuggerUrl":published}))];
                if same_generation {
                    responses.push((
                        "/json/list",
                        json!([{"id":"manual","type":"page","title":"New tab"}]),
                    ));
                }
                for (path, body) in responses {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut socket = BufReader::new(socket);
                    let mut line = String::new();
                    socket.read_line(&mut line).await.unwrap();
                    assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
                    loop {
                        line.clear();
                        socket.read_line(&mut line).await.unwrap();
                        assert!(!line.to_lowercase().starts_with("upgrade:"));
                        if line == "\r\n" {
                            break;
                        }
                    }
                    let body = body.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            });
            let browser = ManagedBrowserInstance {
                id: "browser".into(),
                profile_id: "profile".into(),
                pid: std::process::id(),
                cdp_endpoint: endpoint,
                desktop: None,
                active_session_ids: vec![],
            };
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let result = rail_targets(&browser, &client).await;
            if same_generation {
                let Observation::Live { targets, .. } = result else {
                    panic!("matching HTTP census should be live")
                };
                assert_eq!(targets["targetInfos"][0]["targetId"], "manual");
            } else {
                assert!(matches!(result, Observation::Unknown));
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn live_workspace_title_observation_reads_only_exact_targets() {
        use futures_util::{SinkExt, StreamExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/devtools/browser/synthetic",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request["method"], "SystemInfo.getProcessInfo");
            ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"id":request["id"],"result":{"processInfo":[{"type":"browser","id":std::process::id()}]}}).to_string())).await.unwrap();
            let request: Value =
                serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(
                request["method"], "Target.getTargets",
                "inventory must never activate a tab or evaluate page scripts"
            );
            ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"id":request["id"],"result":{"targetInfos":[
                {"targetId":"target", "type":"page", "title":"P237 installed dev inspection", "url":"data:text/html,<title>P237 installed dev inspection</title>"},
                {"targetId":"other", "type":"page", "title":"Other browser page", "url":"https://other.test"}
            ]}}).to_string())).await.unwrap();
        });
        let mut state = BrowserSessionState::default();
        state.browsers.insert(
            "browser".into(),
            ManagedBrowserInstance {
                id: "browser".into(),
                profile_id: "profile".into(),
                pid: std::process::id(),
                cdp_endpoint: endpoint,
                desktop: None,
                active_session_ids: vec!["session".into()],
            },
        );
        // Unavailable peers must not terminate collection of healthy browsers.
        state.browsers.insert(
            "a-unavailable".into(),
            ManagedBrowserInstance {
                id: "a-unavailable".into(),
                profile_id: "other".into(),
                pid: 0,
                cdp_endpoint: "ws://127.0.0.1:1".into(),
                desktop: None,
                active_session_ids: vec![],
            },
        );
        state.tabs.insert(
            "missing".into(),
            ManagedBrowserTab {
                id: "missing".into(),
                target_id: "missing".into(),
                browser_id: "a-unavailable".into(),
                session_id: "missing".into(),
                created_at_ms: 1,
                last_activity_at_ms: 1,
            },
        );
        state.sessions.insert(
            "session".into(),
            ManagedBrowserSession {
                id: "session".into(),
                name: "task".into(),
                profile_id: "profile".into(),
                browser_id: "browser".into(),
                created_at_ms: 1,
                last_activity_at_ms: 1,
                expires_at_ms: 0,
                current_tab_id: Some("tab".into()),
            },
        );
        state.tabs.insert(
            "tab".into(),
            ManagedBrowserTab {
                id: "tab".into(),
                target_id: "target".into(),
                browser_id: "browser".into(),
                session_id: "session".into(),
                created_at_ms: 1,
                last_activity_at_ms: 1,
            },
        );
        let mut status = json!({"workspace":{"browsers":{"browser":{"id":"browser","pid":std::process::id()}},"tabs":{
            "tab":{"browserId":"browser","sessionId":"session","targetId":"target","url":"old"},
            "foreign":{"browserId":"foreign","sessionId":"session","targetId":"target","title":"Preserved"}
        }}});
        enrich(state.clone(), &mut status).await;
        server.await.unwrap();
        assert_eq!(
            status["workspace"]["browsers"]["browser"]["presence"]["state"],
            "live"
        );
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["presence"]["state"],
            "live"
        );
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["title"],
            "P237 installed dev inspection"
        );
        assert!(status["workspace"]["tabs"]["tab"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:"));
        assert_eq!(status["workspace"]["tabs"]["foreign"]["title"], "Preserved");
        assert!(
            status["workspace"]["tabs"].get("missing").is_none(),
            "observation cannot invent published tabs"
        );
        let before = status.clone();
        status["workspace"]["tabs"]["tab"]["targetId"] = json!("replacement");
        publish(
            &state,
            &state.browsers["browser"],
            &Observation::Live {
                targets: json!({"targetInfos":[{"targetId":"target","type":"page","title":"Wrong"}]}),
                processes: BTreeSet::new(),
            },
            "live",
            &mut status,
            None,
        );
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["title"],
            before["workspace"]["tabs"]["tab"]["title"]
        );
    }
    #[test]
    fn workspace_presence_requires_native_window_and_exact_browser_family() {
        let mut browser = ManagedBrowserInstance {
            id: "browser".into(),
            profile_id: "profile".into(),
            pid: 42,
            cdp_endpoint: "ws://127.0.0.1:1".into(),
            desktop: Some(agent_browser_service_model::RemoteViewFixedDesktop {
                desktop_id: "owned".into(),
                generation: 7,
                friendly_route_label: "Synthetic".into(),
            }),
            active_session_ids: vec![],
        };
        let observed = Observation::Live {
            targets: json!({"targetInfos":[]}),
            processes: BTreeSet::from([42, 43]),
        };
        let key = ("owned".into(), 7);
        let mut native = BTreeMap::new();
        assert_eq!(browser_presence(&browser, &observed, &native), "unknown");
        native.insert(key.clone(), None);
        assert_eq!(browser_presence(&browser, &observed, &native), "absent");
        let mut windows: RemoteViewApplicationWindows = serde_json::from_value(json!({"schemaVersion":1,"operation":"desktop.windows","desktopId":"owned","generation":7,"viewingGeneration":1,"windows":[]})).unwrap();
        native.insert(key.clone(), Some(windows.clone()));
        assert_eq!(
            browser_presence(&browser, &observed, &native),
            "absent",
            "empty desktop is not a browser"
        );
        windows.windows.push(serde_json::from_value(json!({"id":1,"pid":99,"title":"Chrome","class":"Chromium","x":0,"y":0,"width":100,"height":100,"active":true,"maximized":true})).unwrap());
        native.insert(key.clone(), Some(windows.clone()));
        assert_eq!(
            browser_presence(&browser, &observed, &native),
            "absent",
            "a peer browser window cannot satisfy this browser's identity"
        );
        windows.windows[0].pid = None;
        native.insert(key.clone(), Some(windows.clone()));
        assert_eq!(
            browser_presence(&browser, &observed, &native),
            "unknown",
            "a window without process attribution cannot prove browser absence"
        );
        windows.windows[0].pid = Some(43);
        native.insert(key.clone(), Some(windows.clone()));
        assert_eq!(browser_presence(&browser, &observed, &native), "live");
        windows.generation = 8;
        native.insert(key, Some(windows));
        assert_eq!(
            browser_presence(&browser, &observed, &native),
            "unknown",
            "stale provider generation is not absence proof"
        );
        assert_eq!(
            browser_presence(&browser, &Observation::Absent, &native),
            "absent"
        );
        browser.desktop = None;
        assert_eq!(
            browser_presence(&browser, &observed, &BTreeMap::new()),
            "live",
            "an observed headless browser needs no invented native desktop"
        );
    }

    #[test]
    fn workspace_presence_retains_tasks_but_marks_missing_targets_absent() {
        let mut state = BrowserSessionState::default();
        let browser = ManagedBrowserInstance {
            id: "browser".into(),
            profile_id: "profile".into(),
            pid: 42,
            cdp_endpoint: "ws://127.0.0.1:1".into(),
            desktop: None,
            active_session_ids: vec!["session".into()],
        };
        state.browsers.insert(browser.id.clone(), browser.clone());
        state.sessions.insert(
            "session".into(),
            ManagedBrowserSession {
                id: "session".into(),
                name: "task".into(),
                profile_id: "profile".into(),
                browser_id: "browser".into(),
                created_at_ms: 1,
                last_activity_at_ms: 1,
                expires_at_ms: 2,
                current_tab_id: Some("tab".into()),
            },
        );
        state.tabs.insert(
            "tab".into(),
            ManagedBrowserTab {
                id: "tab".into(),
                target_id: "exact".into(),
                browser_id: "browser".into(),
                session_id: "session".into(),
                created_at_ms: 1,
                last_activity_at_ms: 1,
            },
        );
        let mut status = json!({"workspace":{"browsers":{"browser":{"id":"browser","pid":42}},"tabs":{"tab":{"browserId":"browser","sessionId":"session","targetId":"exact","url":"retained"}},"handoffs":{"link":{"handoffId":"link"}}}});
        let original = state.clone();
        let missing = Observation::Live {
            targets: json!({"targetInfos":[{"targetId":"peer","type":"page"}]}),
            processes: BTreeSet::from([42]),
        };
        publish(&state, &browser, &missing, "live", &mut status, None);
        assert_eq!(
            status["workspace"]["browsers"]["browser"]["presence"]["state"],
            "live"
        );
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["presence"]["state"],
            "absent"
        );
        assert_eq!(status["workspace"]["tabs"]["tab"]["url"], "retained");
        publish(
            &state,
            &browser,
            &Observation::Unknown,
            "unknown",
            &mut status,
            None,
        );
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["presence"]["state"],
            "unknown"
        );
        let restored = Observation::Live {
            targets: json!({"targetInfos":[{"targetId":"exact","type":"page","title":"Restored"}]}),
            processes: BTreeSet::from([42]),
        };
        publish(&state, &browser, &restored, "live", &mut status, None);
        assert_eq!(
            status["workspace"]["tabs"]["tab"]["presence"]["state"],
            "live"
        );
        assert_eq!(status["workspace"]["handoffs"]["link"]["handoffId"], "link");
        assert_eq!(
            state, original,
            "observation must not rewrite TTL, tasks or custody"
        );
    }
    #[tokio::test]
    async fn workspace_collection_rotates_past_slow_browsers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!(
            "ws://{}/devtools/browser/slow",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                clients.spawn(async move {
                    let _websocket = tokio_tungstenite::accept_async(socket).await.unwrap();
                    std::future::pending::<()>().await;
                });
            }
        });
        let mut browsers = (0..8)
            .map(|index| ManagedBrowserInstance {
                id: format!("slow-{index}"),
                profile_id: "p".into(),
                pid: std::process::id(),
                cdp_endpoint: endpoint.clone(),
                desktop: None,
                active_session_ids: vec![],
            })
            .collect::<Vec<_>>();
        browsers.push(ManagedBrowserInstance {
            id: "last-missing".into(),
            profile_id: "p".into(),
            pid: 0,
            cdp_endpoint: endpoint,
            desktop: None,
            active_session_ids: vec![],
        });
        let first = collect_browsers(browsers.clone(), 0, None).await;
        assert!(!first.contains_key("last-missing"));
        let next = collect_browsers(browsers, 4, None).await;
        assert!(
            matches!(next.get("last-missing"), Some(Observation::Absent)),
            "later groups must receive a turn even when earlier CDP clients stall"
        );
        server.abort();
        let _ = server.await;
    }
}
