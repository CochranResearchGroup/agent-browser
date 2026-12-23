//! Chrome tab-strip ownership for a managed CDP-free browser. The native owner
//! accepts the close only while its window and automation policy still permit it.
use super::*;
use crate::native::browser_session_store::BrowserSessionSqliteStore;
use crate::native::remote_view_application_http::RemoteViewApplicationHttp;
use agent_browser_service_model::RecordedProcessIdentity;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(super) struct Binding {
    process: RecordedProcessIdentity,
    browser_id: String,
    bus_id: String,
    target: NativeTarget,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct NativeTarget {
    bus: String,
    frame: String,
    tab: String,
    close: String,
    close_name: String,
}

#[derive(Deserialize)]
struct NativeStrip {
    bus_id: String,
    tabs: Vec<NativeTarget>,
}

pub(super) struct Context {
    pub(super) browser_id: String,
    pub(super) target: agent_browser_service_model::RemoteViewApplicationTarget,
    pub(super) environment: std::collections::BTreeMap<String, String>,
}

pub(super) fn private_inputs(
    environment: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    ["DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS"]
        .iter()
        .filter_map(|key| {
            environment
                .get(*key)
                .map(|value| ((*key).to_string(), value.clone()))
        })
        .collect()
}

fn observe_strip(
    pid: u32,
    environment: &std::collections::BTreeMap<String, String>,
    bootstrap: bool,
) -> Result<NativeStrip, String> {
    let mut command = std::process::Command::new("/usr/bin/python3");
    command
        .arg("-I")
        .arg("-c")
        .arg(include_str!("chromium_tab_strip.py"))
        .arg(pid.to_string())
        .arg(if bootstrap { "bootstrap" } else { "observe" });
    command.env_clear();
    for key in ["DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS"] {
        if let Some(value) = environment.get(key) {
            command.env(key, value);
        }
    }
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .stdin(std::process::Stdio::null());
    let output = command
        .output()
        .map_err(|_| "browser_native_tab_strip_unavailable")?;
    if !output.status.success() {
        return Err("browser_native_tab_strip_unavailable".into());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "browser_native_tab_strip_unavailable".into())
}

fn document(profile_id: &str) -> String {
    format!("native-bootstrap-tab:{profile_id}")
}

fn open_store(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| "browser_native_tab_binding_store_unavailable".into())
}

fn read_binding(browser: &ManagedBrowserInstance) -> Result<Option<Binding>, String> {
    use rusqlite::OptionalExtension;
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "browser_native_tab_binding_store_unavailable")?;
    let raw: Option<String> = db
        .query_row(
            "SELECT json FROM state_documents
                 WHERE kind=?1 AND json_extract(json,'$.browser_id')=?2
                 AND schema_version='native-bootstrap-tab.v1'",
            params![document(&browser.profile_id), browser.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "browser_native_tab_binding_store_unavailable")?;
    raw.map(|raw| {
        serde_json::from_str(&raw).map_err(|_| "browser_native_tab_binding_invalid".into())
    })
    .transpose()
}

pub(super) fn discard(browser: &ManagedBrowserInstance) {
    if let Ok(path) = BrowserSessionSqliteStore::default_sqlite_path() {
        if let Ok(db) = open_store(&path) {
            let _ = db.execute("DELETE FROM state_documents WHERE kind=?1 AND json_extract(json,'$.browser_id')=?2", params![document(&browser.profile_id),browser.id]);
        }
    }
}

fn client() -> Result<RemoteViewApplicationHttp, String> {
    let origin = std::env::var("AGENT_BROWSER_REMOTE_VIEW_ORIGIN")
        .map_err(|_| "browser_native_tab_owner_unavailable")?;
    RemoteViewApplicationHttp::new(&origin, Duration::from_secs(10))
        .map_err(|_| "browser_native_tab_owner_unavailable".into())
}

/// Resolve the target from the actual owner window, including its process birth.
fn window_request(
    http: &mut RemoteViewApplicationHttp,
    desktop: &agent_browser_service_model::RemoteViewApplicationTarget,
    process: &RecordedProcessIdentity,
) -> Result<Value, String> {
    let target = json!({"desktopId": desktop.viewing_desktop_id,"expectedGeneration":desktop.viewing_generation});
    let snapshot = http.native_operation("observe", &target)?;
    let window =
        crate::native::browser_native_control::original_window(&snapshot, desktop, process)?;
    if window["active"] != true {
        return Err("browser_native_tab_window_inactive".into());
    }
    let display = &snapshot["geometry"]["current"];
    Ok(
        json!({"desktopId":desktop.viewing_desktop_id,"expectedGeneration":desktop.viewing_generation,"windowId":window["id"],"expectedProcessIdentity":window["processIdentity"],
      "expectedWidth":display["width"],"expectedHeight":display["height"],
      "expectedWindow":{"x":window["x"],"y":window["y"],"width":window["width"],"height":window["height"]}}),
    )
}

fn close_candidates(
    http: &mut RemoteViewApplicationHttp,
    request: &Value,
    control_name: &str,
) -> Result<Vec<Value>, String> {
    let mut query = request.clone();
    query["query"] = json!({"role":"push button","name":control_name});
    let mut response = http.native_operation("accessibility_find", &query)?;
    match response["accessibility"]["candidates"].take() {
        Value::Array(candidates) => Ok(candidates),
        _ => Err("browser_native_tab_inventory_unavailable".into()),
    }
}

pub(super) fn capture(
    browser_id: &str,
    profile_id: &str,
    process: RecordedProcessIdentity,
    environment: &std::collections::BTreeMap<String, String>,
) {
    let Ok(path) = BrowserSessionSqliteStore::default_sqlite_path() else {
        return;
    };
    let key = document(profile_id);
    let browser_id = browser_id.to_owned();
    let environment = private_inputs(environment);
    let _ = std::thread::Builder::new()
        .name("browser-native-bootstrap-tab".into())
        .spawn(move || {
            let _ = capture_initial_tab(browser_id, &key, process, &environment, &path);
        });
}

fn capture_initial_tab(
    browser_id: String,
    key: &str,
    process: RecordedProcessIdentity,
    environment: &std::collections::BTreeMap<String, String>,
    path: &Path,
) -> Result<(), String> {
    let strip = observe_strip(process.pid, environment, true)?;
    let [target] = strip.tabs.as_slice() else {
        return Ok(());
    };
    let binding = Binding {
        process,
        browser_id,
        bus_id: strip.bus_id,
        target: target.clone(),
    };
    let mut db = open_store(path)?;
    let transaction = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| "browser_native_tab_binding_store_unavailable")?;
    if !original_live(&binding)? {
        return Ok(());
    }
    let raw = serde_json::to_string(&binding).map_err(|_| "browser_native_tab_binding_invalid")?;
    transaction.execute(
        "INSERT INTO state_documents(kind,schema_version,json)
         VALUES (?1,'native-bootstrap-tab.v1',?2)
         ON CONFLICT(kind) DO UPDATE SET json=excluded.json
         WHERE json_extract(state_documents.json,'$.browser_id') != json_extract(excluded.json,'$.browser_id')",
        params![key,raw],
    ).map_err(|_|"browser_native_tab_binding_store_unavailable")?;
    transaction
        .commit()
        .map_err(|_| "browser_native_tab_binding_store_unavailable".into())
}

pub(super) enum NativeExpiry {
    Absent,
    Close(Box<NativeClose>),
}

pub(super) struct NativeClose {
    http: RemoteViewApplicationHttp,
    request: Value,
    binding: Binding,
}

pub(super) fn prepare(
    browser: &ManagedBrowserInstance,
    context: Option<&Context>,
) -> Result<Option<NativeExpiry>, String> {
    let Some(binding) = read_binding(browser)? else {
        return Ok(None);
    };
    if binding.browser_id != browser.id || binding.process.pid != browser.pid {
        return Err("browser_native_tab_identity_changed".into());
    }
    if !original_live(&binding)? {
        return Ok(Some(NativeExpiry::Absent));
    }
    let context = context
        .filter(|context| context.browser_id == browser.id)
        .ok_or("browser_native_tab_desktop_missing")?;
    if !tab_live(&binding, context)? {
        return Ok(Some(NativeExpiry::Absent));
    }
    let mut http = client()?;
    let mut request = window_request(&mut http, &context.target, &binding.process)?;
    let target = &binding.target;
    let candidates = close_candidates(&mut http, &request, &target.close_name)?;
    let control = candidates
        .iter()
        .find(|control| {
            control["busName"] == target.bus
                && control["path"] == target.close
                && control["parentPath"] == target.tab
                && control["role"] == "push button"
                && control["actions"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|action| action == "press"))
        })
        .ok_or("browser_native_tab_target_unobserved")?;
    request["element"] = json!({"busName":control["busName"],"path":control["path"],"fingerprint":control["fingerprint"]});
    request["action"] = json!("invoke");
    request["actionName"] = json!("press");
    Ok(Some(NativeExpiry::Close(Box::new(NativeClose {
        http,
        request,
        binding,
    }))))
}

/// Native inspection can overlap human use or a Keep open edit. Reuse the
/// current owner projection before the single guarded close goes on the wire.
pub(super) fn verify_due(
    browser: &ManagedBrowserInstance,
    tab: &ManagedBrowserTab,
    now_ms: u64,
) -> Result<(), agent_browser_service_model::BrowserTabExpiryError> {
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    let current =
        BrowserSessionSqliteStore::read_selected_live_target(&path, &browser.id, &tab.target_id)?;
    if current.tabs.get(&tab.id) != Some(tab)
        || current
            .browsers
            .get(&browser.id)
            .is_none_or(|owned| owned.pid != browser.pid || owned.desktop != browser.desktop)
    {
        return Err("browser_native_tab_activity_changed: reassess the updated tab on the next maintenance pass".to_string().into());
    }
    if let Some(hold) = current
        .tab_retention_holds(tab, Some(now_ms), true)
        .into_iter()
        .next()
    {
        return Err(agent_browser_service_model::BrowserTabExpiryError::Retained(Box::new(hold)));
    }
    let due = current
        .tab_lifetimes
        .get(&tab.id)
        .and_then(|policy| policy.inactivity_ms)
        .and_then(|ttl| current.tab_inactivity_window_ms(&tab.id, ttl))
        .is_some_and(|(_, deadline)| now_ms >= deadline);
    if !due {
        return Err(
            "browser_native_tab_retention_changed: preserve the current tab lifetime"
                .to_string()
                .into(),
        );
    }
    Ok(())
}

pub(super) fn retention_error(
    tab: &ManagedBrowserTab,
    error: String,
) -> agent_browser_service_model::BrowserTabExpiryError {
    let code = error.split(':').next().unwrap_or_default();
    let recovery=match code{
        "automation_input_blocked"=>"Close this tab in Remote View, or enable automation using the green arrow to let the owner close it. You can also direct an agent to enable the switch.",
        "browser_native_tab_window_inactive"|"browser_native_window_unverified"=>"Remote View accepts the tab-close action in its active window. The tab remains open until that window is active or you close the tab yourself.",
        "browser_native_tab_binding_missing"=>"The original CDP-free tab was not identified at launch. Close it in Remote View. The owner can retire its browser after the original process exits.",
        "browser_native_tab_close_unobserved"=>"The close has not completed. Check the original tab for a page confirmation dialog; its siblings stay open.",
        _=>return error.into()
    };
    agent_browser_service_model::BrowserTabExpiryError::Retained(Box::new(
        agent_browser_service_model::BrowserRetentionHold {
            scope: "tab".into(),
            target_id: tab.id.clone(),
            browser_id: tab.browser_id.clone(),
            reason_code: code.into(),
            evidence_id: None,
            expires_at_ms: None,
            recovery: recovery.into(),
        },
    ))
}

fn original_live(binding: &Binding) -> Result<bool, String> {
    use crate::process_identity::{observe_process, ProcessObservation};
    match observe_process(binding.process.pid) {
        ProcessObservation::Missing => Ok(false),
        ProcessObservation::Observed(current) => {
            let start = current
                .start_token
                .as_deref()
                .ok_or("browser_native_tab_process_unobserved")?;
            if start != binding.process.start_token {
                return Ok(false);
            }
            if current.executable_path.is_none()
                || current.executable_path != binding.process.executable_path
            {
                return Err("browser_native_tab_process_unobserved".into());
            }
            Ok(true)
        }
        ProcessObservation::Failed { .. } => Err("browser_native_tab_process_unobserved".into()),
    }
}

fn tab_live(binding: &Binding, context: &Context) -> Result<bool, String> {
    if !original_live(binding)? {
        return Ok(false);
    }
    let strip = match observe_strip(binding.process.pid, &context.environment, false) {
        Ok(strip) => strip,
        Err(_) if !original_live(binding)? => return Ok(false),
        Err(error) => return Err(error),
    };
    if !original_live(binding)? {
        return Ok(false);
    }
    if strip.bus_id != binding.bus_id || !strip.tabs.iter().any(|tab| tab.bus == binding.target.bus)
    {
        return Err("browser_native_tab_strip_changed".into());
    }
    Ok(strip
        .tabs
        .iter()
        .any(|node| node.bus == binding.target.bus && node.tab == binding.target.tab))
}

impl NativeExpiry {
    pub(super) fn dispatch(&mut self) -> Result<(), String> {
        if let Self::Close(close) = self {
            let effect = close
                .http
                .native_operation("accessibility_action", &close.request)?;
            if effect["accessibility"]["state"] != "dispatched" {
                return Err("browser_native_tab_close_unobserved".into());
            }
        }
        Ok(())
    }

    /// A delivered Accessibility action can still be cancelled by Chromium's
    /// before-unload dialog. Publish expiry only after physical readback.
    pub(super) fn confirm(
        self,
        context: Option<&Context>,
        dispatch: Result<(), String>,
    ) -> Result<bool, String> {
        let Self::Close(close) = self else {
            return Ok(false);
        };
        let binding = close.binding;
        if !original_live(&binding)? {
            return Ok(true);
        }
        if let Err(error) = &dispatch {
            if error.contains("blocked") || error.contains("disabled") {
                return dispatch.map(|_| false);
            }
        }
        let context = context.ok_or("browser_native_tab_desktop_missing")?;
        // Chromium acknowledges the native press before its tab-strip animation
        // removes the accessible object. Observe that same tab without sending
        // another action. The state mutation guard was dropped after dispatch.
        for delay_ms in [0, 250, 500] {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            if matches!(tab_live(&binding, context), Ok(false)) {
                return Ok(true);
            }
        }
        Err(dispatch
            .err()
            .unwrap_or_else(|| "browser_native_tab_close_unobserved".into()))
    }
}
