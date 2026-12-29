//! Durable host for the ordinary Browser Session Manager path.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_browser_service_model::{
    BrowserDisposableProfilePolicy, BrowserLaunchCustodyStore, BrowserLaunchIntent,
    BrowserProfileCatalog, BrowserSessionEffects, BrowserSessionManager,
    BrowserSessionManagerConfig, BrowserSessionState, CloseBrowserSessionResult,
    CloseBrowserTabResult, OpenBrowserSession, OpenBrowserSessionResult, ReapBrowserSessionsResult,
    RemoteViewDesktopCandidate, SessionEndReason,
};

use super::browser_session_runtime::{
    BrowserManagerRuntime, BrowserManagerRuntimeConfig, BrowserSessionEffectAdapter,
    ManagedBrowserCommandEffects,
};
use super::browser_session_store::task_store::{
    stored_json, RowEdit, SharedSessionStore, StateChanges,
};
#[cfg(test)]
use super::browser_session_store::BrowserSessionJsonStore;
use super::browser_session_store::{BrowserProfileCatalogLoad, BrowserSessionSqliteStore};

#[path = "browser_build_open.rs"]
mod browser_build_open;
#[path = "browser_build_selection.rs"]
pub(crate) mod browser_build_selection;
#[path = "browser_mode_host.rs"]
pub(crate) mod browser_mode_host;
#[path = "browser_native_host.rs"]
mod browser_native_host;
#[path = "browser_operation_lookup.rs"]
mod browser_operation_lookup;
#[path = "browser_session_reconciliation.rs"]
pub(crate) mod reconciliation;

#[path = "workspace_browser_launch.rs"]
pub(crate) mod workspace_browser_launch;

#[path = "profile_duplicate_host.rs"]
mod profile_duplicate_host;

const DEFAULT_SESSION_IDLE_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_DISPOSABLE_CLEANUP_DELAY_MS: u64 = 300_000;
const DEFAULT_DISPOSABLE_POLICY_ID: &str = "default";

pub(crate) type DefaultBrowserSessionHost = BrowserSessionHost<
    SharedSessionStore,
    super::browser_session_remote_view::RuntimeSessionEffects,
>;

/// Foreground and maintenance retain independent adapters over the same durable
/// owner state. Provider waits in maintenance must not hold the request mutex;
/// SQLite publication and lifecycle custody still fence conflicting effects.
#[derive(Default)]
pub(crate) struct BrowserSessionHosts {
    pub(crate) requests: std::sync::Mutex<Option<DefaultBrowserSessionHost>>,
    pub(crate) maintenance: std::sync::Mutex<Option<DefaultBrowserSessionHost>>,
}

pub(crate) type SharedBrowserSessionHost = std::sync::Arc<BrowserSessionHosts>;

/// Validate pending-human configuration before any owner or browser effect.
/// Zero selects no automatic deadline; ordinary agent work has no human hold.
fn unattended_contacts_enrichment(command: &serde_json::Value) -> bool {
    command["originKind"] == "agent"
        && command["serviceName"] == "contacts-receipts"
        && command["manualLogin"] != true
        && command["leaveOpen"] != true
        && matches!(pending_human_retention(command), Ok(None))
        && command.get("resumeHandoffId").is_none()
}

fn pending_human_retention(command: &serde_json::Value) -> Result<Option<u64>, String> {
    let human_handoff = match command.get("humanHandoff") {
        None => false,
        Some(value) => value.as_bool().ok_or("remote_view_human_handoff_invalid")?,
    };
    if !human_handoff {
        return Ok(None);
    }
    let ttl = match command.get("pendingHumanRetentionMs") {
        Some(value) => value
            .as_u64()
            .ok_or("remote_view_pending_human_retention_invalid")?,
        None => configured_u64("AGENT_BROWSER_PENDING_HUMAN_RETENTION_MS", 0)?,
    };
    if ttl != 0 {
        command
            .get("activityAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_else(current_unix_ms)
            .checked_add(ttl)
            .ok_or("remote_view_pending_human_retention_invalid")?;
    }
    Ok(Some(ttl))
}

/// One route definition shared by sockets, scheduler admission and execution.
pub(crate) fn ordinary_managed_action(action: &str) -> bool {
    !super::actions::action_skips_browser_launch(action)
        && !matches!(action, "tab_switch" | "window_new")
}

pub(crate) fn managed_command_session_name(lane: &str, command: &serde_json::Value) -> String {
    optional_string(command, "sessionName")
        .unwrap_or(lane)
        .to_string()
}

fn matching_ordinary_session(
    state: &BrowserSessionState,
    name: &str,
    command: &serde_json::Value,
) -> bool {
    let profile = optional_string(command, "profileId")
        .or_else(|| optional_string(command, "runtimeProfile"));
    state.sessions.values().any(|session| {
        session.name == name && profile.is_none_or(|profile| session.profile_id == profile)
    })
}

/// Read retained session routing without constructing a runtime or launching.
pub(crate) fn retained_managed_session_selected(name: &str, command: &serde_json::Value) -> bool {
    BrowserSessionSqliteStore::default_sqlite()
        .and_then(|store| store.load_focus_ownership())
        .is_ok_and(|state| matching_ordinary_session(&state, name, command))
}

/// Metadata-only selection. No host construction, provider read or browser launch.
pub(crate) async fn shared_managed_request_selected(
    shared: SharedBrowserSessionHost,
    name: String,
    command: serde_json::Value,
) -> Result<bool, String> {
    let action = command
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !ordinary_managed_action(action) {
        return Ok(false);
    }
    tokio::task::spawn_blocking(move || {
        let host = shared
            .requests
            .lock()
            .map_err(|_| "browser_session_host_lock_poisoned")?;
        if let Some(host) = host.as_ref() {
            return Ok(host.effects.admits_ordinary_sessions()
                || matching_ordinary_session(host.state(), &name, &command));
        }
        if super::browser_session_remote_view::remote_view_settings_present() {
            return Ok(true);
        }
        Ok(matching_ordinary_session(
            &BrowserSessionSqliteStore::default_sqlite()?.load_focus_ownership()?,
            &name,
            &command,
        ))
    })
    .await
    .map_err(|_| "browser_session_host_join_failed")?
}

/// Observe an executable through the existing cross-namespace process adapter.
/// Retained browsers can outlive the runtime host that launched them.
fn shared_browser_executable(pid: u32) -> Result<Option<PathBuf>, String> {
    match crate::process_identity::observe_process(pid) {
        crate::process_identity::ProcessObservation::Missing => Ok(None),
        crate::process_identity::ProcessObservation::Observed(observation) => observation
            .executable_path
            .map(PathBuf::from)
            .map(Some)
            .ok_or_else(|| format!("browser_build_process_identity_unavailable:pid={pid}")),
        crate::process_identity::ProcessObservation::Failed { reason } => Err(format!(
            "browser_build_process_identity_unavailable:pid={pid}:{reason}"
        )),
    }
}

/// Select the existing-tab operator workflow, never profile acquisition or
/// navigation. This is dispatch shape only; the owner still verifies the signed
/// focus, current target binding and Native readiness before any effect.
pub(crate) fn existing_native_task_handoff(command: &serde_json::Value) -> bool {
    command["action"] == "remote_view_open"
        && command["operatorFocus"] == true
        && command["dryRun"] != true
        && command.get("url").is_none()
        && command["browserId"]
            .as_str()
            .is_some_and(|id| id.starts_with("browser:"))
        && ["sessionName", "targetId"].iter().all(|field| {
            command
                .get(field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
}

/// A projection lives for one request. Preserve the ordinary owner's cached
/// history if the request did not already reload a complete publication.
fn restore_selection_history(
    state: &mut BrowserSessionState,
    old: BrowserSessionState,
    addressed_tabs: &std::collections::BTreeSet<String>,
) {
    state.task_operations = old.task_operations;
    state.task_artifact_references = old.task_artifact_references;
    state.navigation_history = old.navigation_history;
    state.navigation_daily_summaries = old.navigation_daily_summaries;
    state.history_compaction_events = old.history_compaction_events;
    state.session_history = old.session_history;
    state.tab_history = old.tab_history;
    state.remote_view_tab_handoffs.extend(
        old.remote_view_tab_handoffs
            .into_iter()
            .filter(|(_, link)| !addressed_tabs.contains(&link.tab_id)),
    );
}

/// Open a client-selected persistent profile through the application pool.
/// Explicit paths are registered once; a changed ID/path binding fails closed.
pub(crate) async fn execute_shared_remote_view_open(
    shared: SharedBrowserSessionHost,
    name: String,
    mut command: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    use super::browser_launch_custody_store::{
        initial_open_readback, pending_initial_open_outcome, InitialOpenAdmission,
        InitialOpenOutcome,
    };
    command["humanHandoff"] = serde_json::json!(true);
    pending_human_retention(&command)?;
    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let reads_before = super::browser_session_store::session_snapshot_read_count();
        let measured = |mut reply: serde_json::Value, projected: bool| {
            if std::env::var_os("AGENT_BROWSER_DEBUG").is_some() {
                reply["browserSession"]["selectionDiagnostics"] = serde_json::json!({
                    "projected": projected, "ownerMs": started.elapsed().as_millis(),
                    "ownerSnapshotReads": super::browser_session_store::session_snapshot_read_count() - reads_before
                });
            }
            Some(reply)
        };
        let mut shared = shared
            .requests
            .lock()
            .map_err(|_| "browser_session_host_lock_poisoned")?;
        if shared.is_none() {
            *shared = Some(load_default_browser_session_host()?);
        }
        let host = shared.as_mut().ok_or("browser_session_host_missing")?;
        let selection = command.get("url").is_none()
            && command["browserId"].is_string() && command["targetId"].is_string();
        if selection && host.state == host.persisted_state
            && host.effects.pending_launch_intent().is_none()
            && host.effects.pending_idle_retirement_ids().is_empty()
            && host.effects.pending_browser_activity_ids().is_empty()
        {
            let (current, catalog) = host.persistence.with(|store| {
                store.load_selection_snapshot(
                    required_string(&command, "browserId")?,
                    required_string(&command, "targetId")?,
                )
            })?;
            current.retention_policy.validate()?;
            let addressed_tabs = current.tabs.values()
                .filter(|tab| command["browserId"] == tab.browser_id && command["targetId"] == tab.target_id)
                .map(|tab| tab.id.clone()).collect::<std::collections::BTreeSet<_>>();
            host.refreshed_revision = None;
            host.change_cursor = None;
            let old_baseline = std::mem::replace(&mut host.persisted_state, current.clone());
            let old_state = std::mem::replace(&mut host.state, current);
            host.catalog = catalog;
            host.selection_projection = true;
            let result = (|| {
                super::browser_host_control::check_state(&host.state, &name, &command)?;
                super::browser_host_reconnect::check_state(&host.state, &name, &command)?;
                super::browser_host_policy::prepare_command(&host.state, &name, &mut command)?;
                if command.get("openRequestId").is_some() {
                    return Err("openRequestId addresses a browser launch. Use the existing target handoff without an Open request ID.".into());
                }
                host.prepare_existing_task_handoff(&name, &command).map(|reply| measured(reply, true))
            })();
            if host.selection_projection {
                restore_selection_history(&mut host.state, old_state, &addressed_tabs);
                restore_selection_history(&mut host.persisted_state, old_baseline, &addressed_tabs);
                host.selection_projection = false;
            }
            return result;
        }
        host.refresh_before_ordinary_command()?;
        super::browser_host_control::check_state(&host.state, &name, &command)?;
        super::browser_host_reconnect::check_state(&host.state, &name, &command)?;
        super::browser_host_policy::prepare_command(&host.state, &name, &mut command)?;
        super::browser_host_policy::check_state(&host.state, &name, &command)?;
        if command.get("url").is_none() && command.get("browserId").is_some() && command.get("targetId").is_some() {
            if command.get("openRequestId").is_some() {
                return Err("openRequestId addresses a browser launch. Use the existing target handoff without an Open request ID.".into());
            }
            return host.prepare_existing_task_handoff(&name, &command).map(|reply| measured(reply, false));
        }
        validate_handoff_ttl(&command, current_unix_ms(), &agent_browser_service_model::BrowserRetentionPolicy::default())?;
        let initial_open = if let Some(request_id) = optional_string(&command, "openRequestId") {
            let scope = required_string(&command, "initialOpenCallerScope")?;
            let fingerprint = required_string(&command, "initialOpenIntentFingerprint")?;
            let owner_request_id = required_string(&command, "id")?;
            // Ordinary Open policy checks above also apply to original readback.
            match host.persistence.with(|store| {
                store.admit_initial_open_request(scope, request_id, fingerprint, Some(owner_request_id))
            })? {
                InitialOpenAdmission::New(_) => Some((scope.to_owned(), request_id.to_owned(), fingerprint.to_owned())),
                InitialOpenAdmission::Existing { owner_request_id, outcome } => {
                    return Ok(Some(serde_json::json!({
                        "initialOpenReadback":initial_open_readback(request_id, &owner_request_id, outcome)
                    })));
                }
            }
        } else {
            None
        };
        if command["browserBuild"] == "cdp_free_headed" {
            command["manualLogin"] = serde_json::json!(true);
        }
        let selected_build = optional_string(&command, "browserBuild");
        let selected_executable = selected_build
            .map(browser_build_selection::launch_build_executable)
            .transpose()?;
        if let Some(path) = &selected_executable {
            let expected = path
                .canonicalize()
                .map_err(|_| "browser_build_executable_unavailable")?;
            let profile = optional_string(&command, "runtimeProfile")
                .or_else(|| optional_string(&command, "profileId"));
            for browser in host
                .state
                .browsers
                .values()
                .filter(|browser| profile == Some(browser.profile_id.as_str()))
            {
                let Some(actual) = shared_browser_executable(browser.pid)? else {
                    // Idle cleanup can leave retained logical ownership.
                    // Recovery below checks absence and launches the selected build.
                    continue;
                };
                if actual != expected {
                    return Err("browser_build_reuse_conflict".into());
                }
            }
            if let Some(profile) = profile {
                host.state.profile_executables.insert(profile.into(), expected.to_string_lossy().into_owned());
                host.commit_state()?;
                host.effects.select_profile_browser_executable(
                    profile.into(), expected.to_string_lossy().into_owned(),
                )?;
            } else {
                host.effects
                    .select_browser_executable(expected.to_string_lossy().into_owned())?;
            }
        }

        // Restore retained runtime ownership before navigation uses its target.
        // The manager handles live reuse and positively absent idle-cleaned owners.
        if let Some(profile) = optional_string(&command, "runtimeProfile") {
            let retained: Vec<String> = host.state.browsers.values()
                .filter(|browser| browser.profile_id == profile)
                .map(|browser| browser.id.clone())
                .collect();
            for browser_id in retained {
                host.require_explicit_hosted_recovery(&browser_id)?;
                host.manager()?.recover_retained_browser(&browser_id)?;
                host.commit_state()?;
            }
        }
        let response = host.execute_managed_command(&name, &command);
        if let Some((scope, request_id, fingerprint)) = initial_open {
            let outcome = match &response {
                Ok(Some(response)) if response["success"] == true => {
                    let identity = &response["browserSession"];
                    Some(InitialOpenOutcome::Opened {
                        task_id: required_string(identity, "sessionId")?.into(),
                        profile_id: required_string(identity, "profileId")?.into(),
                        browser_id: required_string(identity, "browserId")?.into(),
                    })
                }
                Ok(Some(response)) => response["error"].as_str().and_then(pending_initial_open_outcome),
                Err(error) => pending_initial_open_outcome(error),
                Ok(None) => None,
            };
            if let Some(outcome) = outcome {
                host.persistence.with(|store| {
                    store.record_initial_open_outcome(&scope, &request_id, &fingerprint, outcome)
                })?;
            }
        }
        let mut response = response?;
        if let Some(response) = response
            .as_mut()
            .filter(|response| response["success"] == true)
        {
            let identity = response["browserSession"].clone();
            if let Some(build) = selected_build {
                let browser = host
                    .state
                    .browsers
                    .get(required_string(&identity, "browserId")?)
                    .ok_or("browser_build_process_identity_missing")?;
                let actual = shared_browser_executable(browser.pid)?
                    .ok_or("browser_build_process_identity_unavailable")?;
                if selected_executable
                    .as_ref()
                    .and_then(|path| path.canonicalize().ok())
                    .as_ref()
                    != Some(&actual)
                {
                    return Err("browser_build_executable_mismatch".into());
                }
                let profile_id = browser.profile_id.clone();
                host.state.profile_executables.insert(profile_id, actual.to_string_lossy().into_owned());
                host.commit_state()?;
                response["browserBuildProof"] = serde_json::json!({
                    "state":"matched", "requestedBrowserBuild":build,
                    "selectedBrowserBuild":build, "actualExecutablePath":actual,
                });
            }

            let handoff_id = required_string(&identity, "handoffId")?;
            if host.effects.admits_ordinary_sessions() {
                let presentation = host.handle_command_result(&serde_json::json!({
                    "action":"service_remote_view_handoff_resolve",
                    "handoffId":handoff_id,
                    "nativeDesktop":true,
                }))?;
                response["presentationState"] = serde_json::json!("native_desktop");
                response["operatorVisible"] = presentation["operatorVisible"].clone();
                return Ok(Some(response.clone()));
            }
            let now_ms = current_unix_ms();
            let presentation = host.resolve_tab_handoff_view(handoff_id, now_ms).and_then(|view| {
                host.qualify_tab_handoff_presentation(handoff_id, &view, now_ms)?;
                Ok(view)
            });
            match presentation {
                Ok(view) => {
                    response["presentationState"] = serde_json::json!(view.presentation_state);
                    response["operatorVisible"] = serde_json::json!({"state":"ready","proofScope":"addressed_tab_owned_window_and_installed_transport"});
                }
                Err(error) => response["presentationError"] = serde_json::json!(error),
            }
        }
        Ok(response)
    })
    .await
    .map_err(|_| "browser_session_host_join_failed")?
}

pub(crate) async fn execute_shared_managed_command(
    shared: SharedBrowserSessionHost,
    name: String,
    command: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    if command["action"] == "navigate"
        && optional_string(&command, "browserBuild").is_some()
        && super::browser_session_remote_view::remote_view_settings_present()
    {
        let original = command.clone();
        let result = execute_shared_remote_view_open(shared, name, command).await;
        record_managed_outcome(&original, &result);
        return result;
    }
    tokio::task::spawn_blocking(move || {
        // Recorded on this thread: the awaiting caller may already be gone.
        let result = run_shared_managed_command(&shared, &name, &command);
        if result.is_err() {
            // A host that never ran the command has not recorded it either.
            record_managed_outcome(&command, &result);
        }
        result
    })
    .await
    .map_err(|_| "browser_session_host_join_failed")?
}

/// `Ok(None)` means another owner handles the command and records its outcome.
fn record_managed_outcome(
    command: &serde_json::Value,
    result: &Result<Option<serde_json::Value>, String>,
) {
    let refused = serde_json::json!({"success":false});
    let response = match result {
        Ok(Some(response)) => response,
        Ok(None) => return,
        Err(_) => &refused,
    };
    super::browser_task_operations::record_owner_outcome(command, response);
}

fn run_shared_managed_command(
    shared: &SharedBrowserSessionHost,
    name: &str,
    command: &serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    let mut host = shared
        .requests
        .lock()
        .map_err(|_| "browser_session_host_lock_poisoned")?;
    if host.is_none() {
        if !super::browser_session_remote_view::remote_view_settings_present()
            && !matching_ordinary_session(
                &BrowserSessionSqliteStore::default_sqlite()?.load_focus_ownership()?,
                name,
                command,
            )
        {
            return Ok(None);
        }
        *host = Some(load_default_browser_session_host()?);
    }
    // An idle task could expire during input. Wait for an existing pass
    // outside the request mutex, then refresh and recheck all selectors.
    // Recent tasks can proceed even if maintenance is waiting on a provider.
    let page_action = command.get("taskOperationExpected").is_some()
        && matches!(
            command["action"].as_str(),
            Some("click" | "fill" | "evaluate")
        );
    let _maintenance;
    if page_action {
        let current = host.as_mut().ok_or("browser_session_host_missing")?;
        current.refresh_before_ordinary_command()?;
        let task = command["taskOperationExpected"]["context"]["taskId"]
            .as_str()
            .unwrap_or_default();
        if !current.activity_can_wait(task, current_unix_ms()) {
            drop(host);
            _maintenance = shared
                .maintenance
                .lock()
                .map_err(|_| "browser_session_host_lock_poisoned")?;
            host = shared
                .requests
                .lock()
                .map_err(|_| "browser_session_host_lock_poisoned")?;
        }
    }
    let host = host.as_mut().ok_or("browser_session_host_missing")?;
    let mut activity = Vec::new();
    let result = host.execute_with_activity(name, command, page_action.then_some(&mut activity));
    if activity.is_empty() {
        settle_or_record(host, command, &result);
    } else {
        let refused = serde_json::json!({"success":false});
        let response = result
            .as_ref()
            .ok()
            .and_then(|value| value.as_ref())
            .unwrap_or(&refused);
        // Activity was staged outside the cache. The next refresh reads
        // committed rows, even if the owner lost the commit response.
        host.refreshed_revision = None;
        let ids = host.effects.pending_browser_activity_ids();
        let receipts = (!ids.is_empty()).then_some((&host.persisted_state, ids.as_slice()));
        if !host
            .persistence
            .settle_task_operation(command, response, &activity, receipts)?
        {
            return Err("browser_task_operation_uncertain:inspect the original request before further input".into());
        }
        if receipts.is_some() {
            host.effects.finish_idle_retirement_publication(&[])?;
        }
    }
    result
}

/// Settle while the host is still held, so activity times join the outcome.
/// Failed joint page writes leave the original operation uncertain.
fn settle_or_record<P: BrowserSessionPersistence, E: BrowserSessionEffects>(
    host: &mut BrowserSessionHost<P, E>,
    command: &serde_json::Value,
    result: &Result<Option<serde_json::Value>, String>,
) {
    let refused = serde_json::json!({"success":false});
    let response = match result {
        Ok(Some(response)) => response,
        Ok(None) => return,
        Err(_) => &refused,
    };
    if host.settle_managed_command(command, response) == Ok(true) {
        return;
    }
    super::browser_task_operations::record_owner_outcome(command, response);
    if let Err(error) = host.publish_pending_activity() {
        use std::io::Write;
        // The next command publishes it again; the reply must still go out.
        let _ = writeln!(
            std::io::stderr(),
            "Could not publish session activity: {}",
            error.split(':').next().unwrap_or("unknown")
        );
    }
}

/// Explicit managed closure never falls back to a different daemon or launches
/// a replacement. Authenticate before constructing the retained runtime owner.
pub(crate) async fn close_shared_operator_tab(
    shared: SharedBrowserSessionHost,
    command: serde_json::Value,
) -> Result<serde_json::Value, String> {
    tokio::task::spawn_blocking(move || {
        use super::service_store::{LockedServiceStateRepository, ServiceStateRepository};
        let mut host = shared
            .requests
            .lock()
            .map_err(|_| "browser_session_host_lock_poisoned")?;
        let snapshot = LockedServiceStateRepository::default_json()?.load_snapshot()?;
        super::stream::verify_operator_tab_close(&snapshot, &command)?;
        if host.is_none() {
            *host = Some(load_default_browser_session_host()?);
        }
        host.as_mut()
            .ok_or("browser_session_host_missing")?
            .close_operator_tab(&command)
    })
    .await
    .map_err(|_| "browser_session_host_join_failed")?
}

/// Temporary opt-in timings for the native handoff resume path.
pub(crate) struct HandoffTiming {
    stage: &'static str,
    started: Option<std::time::Instant>,
}

impl HandoffTiming {
    pub(crate) fn start(stage: &'static str) -> Self {
        let enabled = std::env::var("AGENT_BROWSER_HANDOFF_TIMING").as_deref() == Ok("1");
        Self {
            stage,
            started: enabled.then(std::time::Instant::now),
        }
    }
}

impl Drop for HandoffTiming {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "[DEBUG-handoff-timing] stage={} elapsed_us={}",
                self.stage,
                started.elapsed().as_micros()
            );
        }
    }
}

/// Both socket dispatch and queued service resolution borrow the same owner.
pub(crate) async fn resolve_shared_handoff_command(
    shared: SharedBrowserSessionHost,
    command: serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    let Some(id) = optional_string(&command, "handoffId").map(str::to_string) else {
        return Ok(None);
    };
    let queue = HandoffTiming::start("daemon_dispatch");
    tokio::task::spawn_blocking(move || {
        drop(queue);
        let lock = HandoffTiming::start("session_request_lock");
        let mut host = shared
            .requests
            .lock()
            .map_err(|_| "browser_session_host_lock_poisoned")?;
        drop(lock);
        if host.is_none() {
            if !BrowserSessionSqliteStore::default_sqlite()?
                .load_session_state()?
                .remote_view_tab_handoffs
                .contains_key(&id)
            {
                return Ok(None);
            }
            *host = Some(load_default_browser_session_host()?);
        }
        let host = host.as_mut().ok_or("browser_session_host_missing")?;
        host.refresh_before_ordinary_command()?;
        if !host.state().remote_view_tab_handoffs.contains_key(&id) {
            return Ok(None);
        }
        // Native Remote View owns operator authentication and desktop access.
        // Ordinary client resolution must not issue a separate viewer grant.
        let mut command = command;
        if host.effects.admits_ordinary_sessions() {
            command["nativeDesktop"] = serde_json::json!(true);
        }
        host.handle_command_result(&command).map(Some)
    })
    .await
    .map_err(|_| "browser_session_host_join_failed")?
}

/// Reaping loads retained physical ownership after restart, without admitting
/// launches or creating an empty session host in an unused environment.
pub(crate) fn reap_shared_browser_sessions(
    shared: SharedBrowserSessionHost,
) -> Result<ReapBrowserSessionsResult, String> {
    let maintenance = || {
        shared
            .maintenance
            .lock()
            .map_err(|_| "browser_session_host_lock_poisoned".to_string())
    };
    let mut host = maintenance()?;
    // Initial launch recovery has no TTL requirement and must run for a vacant owner.
    let _ = super::browser_launch_custody_store::reap_initial_launch_claims();
    if host.is_some() {
        return reap_browser_session_host(&mut host, || Ok(None));
    }
    // Cold start may wait for a foreground operation to finish. Never hold
    // both locks. Recheck ownership before installing the independent adapter.
    drop(host);
    let loaded = load_maintenance_host(&shared)?;
    let mut host = maintenance()?;
    reap_browser_session_host(&mut host, || Ok(loaded))
}

fn load_maintenance_host(
    shared: &BrowserSessionHosts,
) -> Result<Option<DefaultBrowserSessionHost>, String> {
    use super::browser_session_store::task_store::file_identity;
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    let identity = file_identity(&path).ok();
    let store = BrowserSessionSqliteStore::default_sqlite()?;
    if !store.has_reap_candidates()? {
        return Ok(None);
    }
    // Copy only persisted state. A slow input must not force a second
    // read of the history. Release the request lock before all SQLite and
    // provider work. The first refresh also covers edits during setup.
    let seed = identity
        .filter(|id| cfg!(unix) && file_identity(&path).as_ref().ok() == Some(id))
        .and_then(|id| {
            let requests = shared.requests.lock().ok()?;
            let owner = requests.as_ref()?;
            if owner.selection_projection || !owner.persistence.owns_database(&id) {
                return None;
            }
            Some((owner.change_cursor?, owner.persisted_state.clone()))
        });
    load_browser_session_host(SharedSessionStore::separate(store), seed).map(Some)
}

fn reap_browser_session_host<P: BrowserSessionPersistence, E: BrowserSessionEffects>(
    host: &mut Option<BrowserSessionHost<P, E>>,
    load: impl FnOnce() -> Result<Option<BrowserSessionHost<P, E>>, String>,
) -> Result<ReapBrowserSessionsResult, String> {
    if host.is_none() {
        *host = load()?;
    }
    match host.as_mut() {
        Some(host) => host.reap_current(),
        None => Ok(ReapBrowserSessionsResult::default()),
    }
}

/// Requests share this process's connection, so a page action finds it warm.
pub(crate) fn load_default_browser_session_host() -> Result<DefaultBrowserSessionHost, String> {
    load_browser_session_host(SharedSessionStore::default_sqlite()?, None)
}

fn load_browser_session_host(
    store: SharedSessionStore,
    seed: Option<(i64, BrowserSessionState)>,
) -> Result<DefaultBrowserSessionHost, String> {
    let legacy_state_path = super::service_store::default_service_state_path()?;
    let session_idle_timeout_ms = configured_u64(
        "AGENT_BROWSER_SESSION_IDLE_TIMEOUT_MS",
        DEFAULT_SESSION_IDLE_TIMEOUT_MS,
    )?;
    let cleanup_delay_ms = configured_u64(
        "AGENT_BROWSER_DISPOSABLE_CLEANUP_DELAY_MS",
        DEFAULT_DISPOSABLE_CLEANUP_DELAY_MS,
    )?;
    let disposable_root = match std::env::var_os("AGENT_BROWSER_DISPOSABLE_PROFILE_ROOT") {
        Some(value) => PathBuf::from(value),
        None => legacy_state_path
            .parent()
            .ok_or_else(|| "browser_session_service_directory_missing".to_string())?
            .join("disposable-profiles"),
    };
    if !disposable_root.is_absolute() {
        return Err("browser_disposable_root_not_absolute".to_string());
    }
    let display = std::env::var("AGENT_BROWSER_SESSION_DISPLAY").ok();
    // Remote View desktop candidates must arrive through its public consumer
    // contract. Never reconstruct them from Agent Browser's legacy route pool.
    let remote_view = super::browser_session_remote_view::configured_remote_view()?;
    let remote_view_desktops = Vec::new();
    let runtime = BrowserManagerRuntime::start(BrowserManagerRuntimeConfig {
        headless: display.is_none(),
        executable_path: crate::flags::managed_browser_executable()?,
        display,
        remote_headed: false,
        maximum_browser_processes: None,
        remote_view_desktop_contexts: Vec::new(),
    })?;
    let effects = super::browser_session_remote_view::runtime_effects(
        BrowserSessionEffectAdapter::new(runtime),
        remote_view,
    )?;
    let mut host = BrowserSessionHost::load_with_seed(
        store,
        seed,
        effects,
        &legacy_state_path,
        BrowserSessionHostConfig {
            session_idle_timeout_ms,
            remote_view_desktops,
            default_disposable_policy: Some(BrowserDisposableProfilePolicy {
                id: DEFAULT_DISPOSABLE_POLICY_ID.to_string(),
                user_data_root: disposable_root.to_string_lossy().into_owned(),
                cleanup_delay_ms,
                maximum_retained_profiles: 20,
                maximum_total_bytes: 10 * 1024 * 1024 * 1024,
            }),
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        },
    )?;
    let mut policy = host.state.retention_policy.clone();
    if std::env::var_os("AGENT_BROWSER_DURABLE_HANDOFF_TTL_MS").is_some() {
        let ttl = configured_u64("AGENT_BROWSER_DURABLE_HANDOFF_TTL_MS", 0)?;
        policy.durable_handoff_ttl_ms = (ttl != 0).then_some(ttl);
    }
    if std::env::var_os("AGENT_BROWSER_DISPOSABLE_HANDOFF_TTL_MS").is_some() {
        let ttl = configured_u64("AGENT_BROWSER_DISPOSABLE_HANDOFF_TTL_MS", 0)?;
        policy.disposable_handoff_ttl_ms = Some(ttl);
    }
    if std::env::var_os("AGENT_BROWSER_DISPOSABLE_INACTIVITY_MS").is_some() {
        policy.disposable_inactivity_ms =
            configured_u64("AGENT_BROWSER_DISPOSABLE_INACTIVITY_MS", 86_400_000)?;
    }
    policy.validate()?;
    if host.state.retention_policy != policy {
        host.state.retention_policy = policy;
        host.commit_state()?;
    }
    Ok(host)
}

fn configured_u64(name: &str, default: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<u64>()
            .map_err(|error| format!("browser_session_config_invalid:{name}:{error}")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(format!("browser_session_config_invalid:{name}:{error}")),
    }
}

type OwnerRevision = Option<(i64, u64)>;

pub(crate) trait BrowserSessionPersistence {
    fn owner_revision(&self) -> OwnerRevision {
        None
    }

    /// Number of the latest stored change, sampled before a full read.
    /// `None` when the store keeps no change log.
    fn change_cursor(&self) -> Option<i64> {
        None
    }

    /// Rows changed since a full read. `None` requires another full read.
    fn changes_since(&self, _cursor: i64) -> Result<Option<StateChanges>, String> {
        Ok(None)
    }

    /// Replace a few unchanged records. `false` leaves the store untouched and
    /// sends the caller through the ordinary merge.
    fn publish_rows(&mut self, _edits: &[RowEdit]) -> Result<bool, String> {
        Ok(false)
    }

    /// Record an action's outcome and its activity times in one commit.
    fn settle_task_operation(
        &mut self,
        _command: &serde_json::Value,
        _response: &serde_json::Value,
        _activity: &[RowEdit],
        _receipts: Option<(&BrowserSessionState, &[String])>,
    ) -> Result<bool, String> {
        Ok(false)
    }

    fn reconnect_request_limit(&self, _task: &str) -> Result<usize, String> {
        Ok(
            super::browser_session_store::task_operation_archive::CapacityPolicy::default()
                .maximum_reconnect_requests,
        )
    }

    /// Non-SQL test adapters retain explicit model defaults; the production SQL
    /// owner reads live policy on each retention/popup admission only.
    fn session_admission_limits(
        &self,
        _task: &str,
    ) -> Result<(usize, usize, &'static str), String> {
        Ok((4096, 64, "backend_default"))
    }

    fn runtime_database_path(&self) -> Result<PathBuf, String> {
        Err("browser_runtime_database_path_unavailable".into())
    }

    /// A new borrowed profile and its lifecycle fence must become visible in
    /// the same transaction. Legacy stores refuse rather than leak admission.
    fn publish_app_attachment(
        &mut self,
        _expected: &BrowserSessionState,
        _next: &BrowserSessionState,
        _expected_catalog: &BrowserProfileCatalog,
        _next_catalog: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        Err("browser_attachment_atomic_publication_unsupported".into())
    }
    /// Publish observed launch custody and the aggregate in one transaction.
    /// Persistence implementations without that facility fail closed.
    fn publish_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
    ) -> Result<(), String> {
        if intent.is_some() {
            return Err("browser_session_launch_publication_unsupported".to_string());
        }
        self.compare_and_save_session_state(expected, state)
    }
    /// Join retirement custody to session publication; legacy stores refuse
    /// this operation instead of publishing a partially settled close.
    fn publish_session_effects(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
        retirement_ids: &[String],
        activity_ids: &[String],
    ) -> Result<(), String> {
        if !retirement_ids.is_empty() || !activity_ids.is_empty() {
            return Err("browser_session_idle_publication_unsupported".into());
        }
        self.publish_session_state(expected, state, intent)
    }
    fn load_session_state(&self) -> Result<BrowserSessionState, String>;
    fn publish_selection_links(
        &mut self,
        _before: &BrowserSessionState,
        _after: &BrowserSessionState,
    ) -> Result<bool, String> {
        Ok(false)
    }
    fn handoff_selection(&self, _id: &str) -> Result<BrowserSessionState, String> {
        self.load_session_state()
    }
    fn focus_ownership(&self) -> Result<BrowserSessionState, String> {
        self.load_session_state()
    }

    fn compare_and_save_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
    ) -> Result<(), String>;
    fn load_or_import_profile_catalog(
        &self,
        legacy_service_state_path: &Path,
    ) -> Result<BrowserProfileCatalogLoad, String>;
    fn save_profile_catalog(&self, catalog: &BrowserProfileCatalog) -> Result<(), String>;
    fn load_owner_snapshot(&self) -> Result<(BrowserSessionState, BrowserProfileCatalog), String> {
        Ok((
            self.load_session_state()?,
            self.load_or_import_profile_catalog(Path::new(""))?.catalog,
        ))
    }
    fn publish_profile_catalog(
        &self,
        expected: &BrowserProfileCatalog,
        next: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        if self.load_or_import_profile_catalog(Path::new(""))?.catalog != *expected {
            return Err("browser_profile_catalog_publication_conflict".into());
        }
        self.save_profile_catalog(next)
    }
}

impl BrowserSessionPersistence for BrowserSessionSqliteStore {
    fn owner_revision(&self) -> OwnerRevision {
        self.connection_revision()
    }

    fn change_cursor(&self) -> Option<i64> {
        BrowserSessionSqliteStore::change_cursor(self).ok()
    }

    fn changes_since(&self, cursor: i64) -> Result<Option<StateChanges>, String> {
        BrowserSessionSqliteStore::changes_since(self, cursor)
    }

    fn publish_rows(&mut self, edits: &[RowEdit]) -> Result<bool, String> {
        BrowserSessionSqliteStore::publish_rows(self, edits)
    }

    fn settle_task_operation(
        &mut self,
        command: &serde_json::Value,
        response: &serde_json::Value,
        activity: &[RowEdit],
        receipts: Option<(&BrowserSessionState, &[String])>,
    ) -> Result<bool, String> {
        super::browser_task_operations::settle(self, command, response, activity, receipts)
    }

    fn publish_selection_links(
        &mut self,
        before: &BrowserSessionState,
        after: &BrowserSessionState,
    ) -> Result<bool, String> {
        BrowserSessionSqliteStore::publish_selection_links(self, before, after)
    }
    fn handoff_selection(&self, id: &str) -> Result<BrowserSessionState, String> {
        self.load_handoff_selection(id)
    }
    fn focus_ownership(&self) -> Result<BrowserSessionState, String> {
        self.load_focus_ownership()
    }

    fn reconnect_request_limit(&self, task: &str) -> Result<usize, String> {
        BrowserSessionSqliteStore::reconnect_request_limit(self, task)
    }

    fn session_admission_limits(&self, task: &str) -> Result<(usize, usize, &'static str), String> {
        BrowserSessionSqliteStore::session_admission_limits(self, task)
    }

    fn runtime_database_path(&self) -> Result<PathBuf, String> {
        self.database_path()
    }

    fn publish_app_attachment(
        &mut self,
        expected: &BrowserSessionState,
        next: &BrowserSessionState,
        expected_catalog: &BrowserProfileCatalog,
        next_catalog: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        self.compare_and_save_app_attachment(expected, next, expected_catalog, next_catalog)
    }
    fn load_owner_snapshot(&self) -> Result<(BrowserSessionState, BrowserProfileCatalog), String> {
        self.load_workspace_snapshot()
    }
    fn publish_profile_catalog(
        &self,
        expected: &BrowserProfileCatalog,
        next: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        self.compare_and_save_profile_catalog(expected, next)
    }

    fn publish_session_effects(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
        retirement_ids: &[String],
        activity_ids: &[String],
    ) -> Result<(), String> {
        if retirement_ids.is_empty() && activity_ids.is_empty() {
            self.publish_session_state(expected, state, intent)
        } else {
            self.publish_session_retirements(expected, state, retirement_ids, intent, activity_ids)
                .map_err(|error| {
                    match error {
                        agent_browser_service_model::BrowserIdleRetirementStoreError::Unavailable => {
                            "browser_session_idle_publication_unavailable"
                        }
                        agent_browser_service_model::BrowserIdleRetirementStoreError::InvalidRecord => {
                            "browser_session_idle_publication_invalid_record"
                        }
                        agent_browser_service_model::BrowserIdleRetirementStoreError::ActivityActive => {
                            "browser_session_idle_publication_activity_active"
                        }
                        agent_browser_service_model::BrowserIdleRetirementStoreError::Conflict
                        | agent_browser_service_model::BrowserIdleRetirementStoreError::ActivityAdmission(_) => {
                            "browser_session_idle_publication_conflict"
                        }
                    }
                    .into()
                })
        }
    }
    fn publish_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
    ) -> Result<(), String> {
        if let Some(intent) = intent {
            self.publish_launch_intent(intent, expected, state)
                .map_err(|_| "browser_session_launch_publication_conflict".to_string())
        } else {
            self.reconcile_session_effects(expected, state)
        }
    }
    fn load_session_state(&self) -> Result<BrowserSessionState, String> {
        BrowserSessionSqliteStore::load_session_state(self)
    }

    fn compare_and_save_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
    ) -> Result<(), String> {
        BrowserSessionSqliteStore::compare_and_save_session_state(self, expected, state)
    }

    fn load_or_import_profile_catalog(
        &self,
        _legacy_service_state_path: &Path,
    ) -> Result<BrowserProfileCatalogLoad, String> {
        BrowserSessionSqliteStore::load_profile_catalog(self)
    }

    fn save_profile_catalog(&self, catalog: &BrowserProfileCatalog) -> Result<(), String> {
        BrowserSessionSqliteStore::save_profile_catalog(self, catalog)
    }
}

/// Delegation only. Each call holds the shared connection for that call.
impl BrowserSessionPersistence for SharedSessionStore {
    fn owner_revision(&self) -> OwnerRevision {
        self.with(|store| Ok(BrowserSessionPersistence::owner_revision(store)))
            .ok()
            .flatten()
    }
    fn change_cursor(&self) -> Option<i64> {
        self.with(|store| Ok(BrowserSessionPersistence::change_cursor(store)))
            .ok()
            .flatten()
    }
    fn changes_since(&self, cursor: i64) -> Result<Option<StateChanges>, String> {
        self.with(|store| BrowserSessionPersistence::changes_since(store, cursor))
    }
    fn publish_rows(&mut self, edits: &[RowEdit]) -> Result<bool, String> {
        self.with(|store| BrowserSessionPersistence::publish_rows(store, edits))
    }
    fn settle_task_operation(
        &mut self,
        command: &serde_json::Value,
        response: &serde_json::Value,
        activity: &[RowEdit],
        receipts: Option<(&BrowserSessionState, &[String])>,
    ) -> Result<bool, String> {
        self.with(|store| {
            BrowserSessionPersistence::settle_task_operation(
                store, command, response, activity, receipts,
            )
        })
    }
    fn publish_selection_links(
        &mut self,
        before: &BrowserSessionState,
        after: &BrowserSessionState,
    ) -> Result<bool, String> {
        self.with(|store| BrowserSessionPersistence::publish_selection_links(store, before, after))
    }
    fn handoff_selection(&self, id: &str) -> Result<BrowserSessionState, String> {
        self.with(|store| BrowserSessionPersistence::handoff_selection(store, id))
    }
    fn focus_ownership(&self) -> Result<BrowserSessionState, String> {
        self.with(|store| BrowserSessionPersistence::focus_ownership(store))
    }
    fn reconnect_request_limit(&self, task: &str) -> Result<usize, String> {
        self.with(|store| BrowserSessionPersistence::reconnect_request_limit(store, task))
    }
    fn session_admission_limits(&self, task: &str) -> Result<(usize, usize, &'static str), String> {
        self.with(|store| BrowserSessionPersistence::session_admission_limits(store, task))
    }
    fn runtime_database_path(&self) -> Result<PathBuf, String> {
        self.with(|store| BrowserSessionPersistence::runtime_database_path(store))
    }
    fn publish_app_attachment(
        &mut self,
        expected: &BrowserSessionState,
        next: &BrowserSessionState,
        expected_catalog: &BrowserProfileCatalog,
        next_catalog: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        self.with(|store| {
            BrowserSessionPersistence::publish_app_attachment(
                store,
                expected,
                next,
                expected_catalog,
                next_catalog,
            )
        })
    }
    fn load_owner_snapshot(&self) -> Result<(BrowserSessionState, BrowserProfileCatalog), String> {
        self.with(|store| BrowserSessionPersistence::load_owner_snapshot(store))
    }
    fn publish_profile_catalog(
        &self,
        expected: &BrowserProfileCatalog,
        next: &BrowserProfileCatalog,
    ) -> Result<(), String> {
        self.with(|store| BrowserSessionPersistence::publish_profile_catalog(store, expected, next))
    }
    fn publish_session_effects(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
        retirement_ids: &[String],
        activity_ids: &[String],
    ) -> Result<(), String> {
        self.with(|store| {
            BrowserSessionPersistence::publish_session_effects(
                store,
                expected,
                state,
                intent,
                retirement_ids,
                activity_ids,
            )
        })
    }
    fn publish_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        intent: Option<&BrowserLaunchIntent>,
    ) -> Result<(), String> {
        self.with(|store| {
            BrowserSessionPersistence::publish_session_state(store, expected, state, intent)
        })
    }
    fn load_session_state(&self) -> Result<BrowserSessionState, String> {
        self.with(|store| BrowserSessionPersistence::load_session_state(store))
    }
    fn compare_and_save_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
    ) -> Result<(), String> {
        self.with(|store| {
            BrowserSessionPersistence::compare_and_save_session_state(store, expected, state)
        })
    }
    fn load_or_import_profile_catalog(
        &self,
        legacy_service_state_path: &Path,
    ) -> Result<BrowserProfileCatalogLoad, String> {
        self.with(|store| {
            BrowserSessionPersistence::load_or_import_profile_catalog(
                store,
                legacy_service_state_path,
            )
        })
    }
    fn save_profile_catalog(&self, catalog: &BrowserProfileCatalog) -> Result<(), String> {
        self.with(|store| BrowserSessionPersistence::save_profile_catalog(store, catalog))
    }
}

#[cfg(test)]
impl BrowserSessionPersistence for super::browser_session_store::BrowserSessionJsonStore {
    fn load_session_state(&self) -> Result<BrowserSessionState, String> {
        self.load_session_state()
    }

    fn compare_and_save_session_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
    ) -> Result<(), String> {
        let current = self.load_session_state()?;
        let (merged, _) = reconciliation::reconcile(expected, state, &current)?;
        self.save_session_state(&merged)
    }

    fn load_or_import_profile_catalog(
        &self,
        legacy_service_state_path: &Path,
    ) -> Result<BrowserProfileCatalogLoad, String> {
        self.load_or_import_profile_catalog(legacy_service_state_path)
    }

    fn save_profile_catalog(&self, catalog: &BrowserProfileCatalog) -> Result<(), String> {
        self.save_profile_catalog(catalog)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BrowserSessionHostConfig {
    pub(crate) session_idle_timeout_ms: u64,
    pub(crate) remote_view_desktops: Vec<RemoteViewDesktopCandidate>,
    pub(crate) default_disposable_policy: Option<BrowserDisposableProfilePolicy>,
    pub(crate) exact_url_history_maximum_bytes: u64,
}

pub(crate) struct BrowserSessionHost<P, E> {
    persistence: P,
    effects: E,
    catalog: BrowserProfileCatalog,
    state: BrowserSessionState,
    persisted_state: BrowserSessionState,
    manager_config: BrowserSessionManagerConfig,
    exact_url_history_maximum_bytes: u64,
    native_use_cursor: usize,
    selection_projection: bool,
    /// Store revision whose session and catalog this host already holds.
    refreshed_revision: OwnerRevision,
    /// Changes up to this number are in `state`. `None` requires a full read.
    change_cursor: Option<i64>,
}

impl<P: BrowserSessionPersistence, E: BrowserSessionEffects> BrowserSessionHost<P, E> {
    pub(crate) fn load(
        persistence: P,
        effects: E,
        legacy_service_state_path: &Path,
        config: BrowserSessionHostConfig,
    ) -> Result<Self, String> {
        Self::load_with_seed(
            persistence,
            None,
            effects,
            legacy_service_state_path,
            config,
        )
    }

    fn load_with_seed(
        mut persistence: P,
        seed: Option<(i64, BrowserSessionState)>,
        effects: E,
        legacy_service_state_path: &Path,
        config: BrowserSessionHostConfig,
    ) -> Result<Self, String> {
        // Sample before loading. Changes during startup are replayed by the
        // first refresh, including removals. A log gap still forces a reload.
        let change_cursor = persistence.change_cursor();
        let previous = if let Some((cursor, mut baseline)) = seed {
            match persistence.changes_since(cursor)? {
                Some(changes) if changes.apply(&mut baseline)? => baseline,
                _ => persistence.load_session_state()?,
            }
        } else {
            persistence.load_session_state()?
        };
        let mut state = previous.clone();
        state.retention_policy.validate()?;
        for link in state.remote_view_tab_handoffs.values_mut() {
            // Migration adds creation metadata without imposing a new lifetime
            // on an existing link or renewing its recorded finite expiry.
            link.initialize_profile_retention(current_unix_ms(), None)?;
        }
        if state != previous {
            persistence.compare_and_save_session_state(&previous, &state)?;
        }
        let mut catalog_load =
            persistence.load_or_import_profile_catalog(legacy_service_state_path)?;
        let original_catalog = catalog_load.catalog.clone();
        let mut catalog_changed = false;
        if let Some(policy) = config.default_disposable_policy {
            if !catalog_load
                .catalog
                .disposable_policies
                .contains_key(&policy.id)
            {
                catalog_load
                    .catalog
                    .disposable_policies
                    .insert(policy.id.clone(), policy);
                catalog_changed = true;
            }
        }
        if catalog_changed {
            persistence.publish_profile_catalog(&original_catalog, &catalog_load.catalog)?;
        }
        Ok(Self {
            persistence,
            effects,
            catalog: catalog_load.catalog,
            persisted_state: state.clone(),
            state,
            manager_config: BrowserSessionManagerConfig {
                session_idle_timeout_ms: config.session_idle_timeout_ms,
                remote_view_desktops: config.remote_view_desktops,
            },
            exact_url_history_maximum_bytes: config.exact_url_history_maximum_bytes,
            native_use_cursor: 0,
            selection_projection: false,
            refreshed_revision: None,
            change_cursor,
        })
    }

    pub(crate) fn open(
        &mut self,
        request: OpenBrowserSession,
    ) -> Result<OpenBrowserSessionResult, String> {
        self.open_with_host_binding(request, None)
    }

    fn open_with_host_binding(
        &mut self,
        request: OpenBrowserSession,
        hosted: Option<agent_browser_service_model::BrowserHostBinding>,
    ) -> Result<OpenBrowserSessionResult, String> {
        self.open_with_host_binding_policy(request, hosted, None)
    }

    fn open_with_host_binding_policy(
        &mut self,
        request: OpenBrowserSession,
        hosted: Option<agent_browser_service_model::BrowserHostBinding>,
        task_policy: Option<&serde_json::Value>,
    ) -> Result<OpenBrowserSessionResult, String> {
        let result = match self.manager()?.open(request.clone()) {
            Err(error)
                if error.starts_with("browser_session_retirement_publication_required:")
                    && !self.effects.pending_idle_retirement_ids().is_empty() =>
            {
                let profile_id = error
                    .strip_prefix("browser_session_retirement_publication_required:")
                    .expect("matched publication boundary");
                let continuation = match &request.profile_intent {
                    agent_browser_service_model::BrowserProfileIntent::Disposable { .. }
                        if self.state.disposable_profiles.contains_key(profile_id) =>
                    {
                        let mut continuation = OpenBrowserSession::existing_disposable(
                            &request.session_name,
                            profile_id,
                            request.activity_at_ms,
                        );
                        continuation.placement = request.placement.clone();
                        continuation
                    }
                    agent_browser_service_model::BrowserProfileIntent::Exact {
                        profile_id: requested,
                    }
                    | agent_browser_service_model::BrowserProfileIntent::ExistingDisposable {
                        profile_id: requested,
                    } if requested == profile_id => request,
                    _ => return Err("browser_session_retirement_continuation_invalid".into()),
                };
                // This is a declared pre-launch phase boundary, not a retry of
                // any unknown effect. Completion failure stops before replacement.
                self.commit_state()?;
                self.manager()?.open(continuation)?
            }
            result => result?,
        };
        if let Some(binding) = hosted {
            capture_host_policy_defaults(&mut self.state, &binding, &result.session_id)?;
            let desktop = self
                .state
                .browsers
                .get(&result.browser_id)
                .and_then(|browser| browser.desktop.clone())
                .ok_or("browser_host_desktop_missing")?;
            self.state.host_bindings.insert(
                result.session_id.clone(),
                agent_browser_service_model::BrowserHostTaskBinding {
                    request: binding,
                    desktop,
                },
            );
        }
        if let Some(policy) = task_policy {
            capture_task_policy(
                &mut self.state,
                &result.session_id,
                &serde_json::json!({"taskPolicy":policy}),
            )?;
        }
        self.commit_state()?;
        Ok(result)
    }

    pub(crate) fn tab_for_navigation(
        &mut self,
        session_id: &str,
        activity_at_ms: u64,
    ) -> Result<agent_browser_service_model::BrowserTabAcquisition, String> {
        let result = self
            .session_manager(session_id)?
            .tab_for_navigation(session_id, activity_at_ms)?;
        self.commit_state()?;
        Ok(result)
    }

    pub(crate) fn record_navigation(
        &mut self,
        session_id: &str,
        url: &str,
        visited_at_ms: u64,
    ) -> Result<agent_browser_service_model::BrowserNavigationRecord, String> {
        let result =
            self.session_manager(session_id)?
                .record_navigation(session_id, url, visited_at_ms)?;
        self.retain_handoff_destination(&result.tab_id, url);
        self.compact_navigation_history()?;
        self.commit_state()?;
        Ok(result)
    }

    fn retain_handoff_destination(&mut self, tab_id: &str, url: &str) {
        for link in self
            .state
            .remote_view_tab_handoffs
            .values_mut()
            .filter(|link| link.tab_id == tab_id)
        {
            if let Some(intent) = &mut link.resume {
                intent.url = Some(url.to_owned());
            }
        }
    }

    fn retain_ordinary_task_handoff(
        &mut self,
        session: &agent_browser_service_model::ManagedBrowserSession,
        tab: &agent_browser_service_model::ManagedBrowserTab,
        command: &serde_json::Value,
        now_ms: u64,
    ) -> Result<agent_browser_service_model::RemoteViewTabHandoff, String> {
        let prior = super::browser_session_remote_view::reusable_tab_handoff(
            &self.state,
            &session.id,
            &tab.id,
        )?;
        let id = prior
            .map(|record| record.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut record = agent_browser_service_model::RemoteViewTabHandoff::for_tab(
            &self.state,
            &id,
            &session.id,
            &tab.id,
        )?;
        if prior.is_none() {
            let ttl = match command.get("handoffTtlMs") {
                Some(value) => Some(
                    value
                        .as_u64()
                        .filter(|ttl| *ttl > 0)
                        .ok_or("remote_view_handoff_ttl_invalid")?,
                ),
                None => self.state.retention_policy.handoff_lifetime_ms(
                    self.state
                        .disposable_profiles
                        .contains_key(&session.profile_id),
                ),
            };
            if let Some(ttl) = ttl {
                let origin = crate::connection::stable_time::authority_now()?.service_origin()?;
                record.renew_link_lifetime(Some(origin), ttl)?;
            } else {
                record.initialize_profile_retention(now_ms, None)?;
            }
            let enrichment_ttl = self.manager_config.session_idle_timeout_ms;
            if unattended_contacts_enrichment(command)
                && enrichment_ttl > 0
                && !self.state.tab_lifetimes.contains_key(&tab.id)
            {
                self.state.tab_lifetimes.insert(
                    tab.id.clone(),
                    agent_browser_service_model::BrowserTabLifetime {
                        inactivity_ms: Some(enrichment_ttl),
                        pressure_inactivity_ms: None,
                    },
                );
                self.state
                    .tab_lifetime_policy_sources
                    .insert(id.clone(), "unattended_enrichment".to_owned());
            }
        }
        record.resume = Some(
            agent_browser_service_model::RemoteViewTabHandoffResumeIntent {
                tab_lifetime: self.state.tab_lifetimes.get(&tab.id).cloned(),
                task_metadata: self.state.tab_metadata.get(&tab.id).cloned(),
                session_name: session.name.clone(),
                profile_id: session.profile_id.clone(),
                disposable_policy_id: self
                    .state
                    .disposable_profiles
                    .get(&session.profile_id)
                    .map(|allocation| allocation.policy_id.clone()),
                url: record.resume.as_ref().and_then(|intent| intent.url.clone()),
            },
        );
        self.state
            .remote_view_tab_handoffs
            .insert(record.id.clone(), record.clone());

        Ok(record)
    }

    pub(crate) fn navigate(
        &mut self,
        session_id: &str,
        url: &str,
        activity_at_ms: u64,
    ) -> Result<agent_browser_service_model::BrowserNavigationRecord, String> {
        let result = self.manager()?.navigate(session_id, url, activity_at_ms)?;
        self.retain_handoff_destination(&result.tab_id, url);
        self.compact_navigation_history()?;
        self.commit_state()?;
        Ok(result)
    }

    pub(crate) fn focus_browser(
        &mut self,
        browser_id: &str,
        target_id: Option<&str>,
        activity_at_ms: u64,
    ) -> Result<agent_browser_service_model::FocusBrowserResult, String> {
        self.refresh_before_ordinary_command()?;
        let browser = self
            .state
            .browsers
            .get(browser_id)
            .cloned()
            .ok_or_else(|| format!("browser_session_browser_not_found:{browser_id}"))?;
        self.effects
            .begin_browser_operation(&self.persisted_state, &browser)?;
        let result = BrowserSessionManager::new(
            &mut self.state,
            &self.catalog,
            &mut self.effects,
            self.manager_config.clone(),
        )
        .focus_browser(browser_id, target_id, activity_at_ms)?;
        self.commit_state()?;
        Ok(result)
    }

    pub(crate) fn new_tab(
        &mut self,
        session_id: &str,
        activity_at_ms: u64,
    ) -> Result<agent_browser_service_model::BrowserTabAcquisition, String> {
        let result = self.manager()?.new_tab(session_id, activity_at_ms)?;
        self.commit_state()?;
        Ok(result)
    }

    pub(crate) fn close_current_tab(
        &mut self,
        session_id: &str,
        activity_at_ms: u64,
    ) -> Result<CloseBrowserTabResult, String> {
        let result = self
            .manager()?
            .close_current_tab(session_id, activity_at_ms)?;
        self.commit_state()?;
        Ok(result)
    }

    /// Resolve the named owner target rather than its mutable current tab.
    /// The physical runtime revalidates operator authority before sending close.
    pub(crate) fn close_operator_tab(
        &mut self,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String>
    where
        E: ManagedBrowserCommandEffects,
    {
        if command["action"] != "tab_close" || command["operatorClose"] != true {
            return Err("operator_tab_close_binding_changed".into());
        }
        let browser_id = required_string(command, "browserId")?;
        let target_id = required_string(command, "targetId")?;
        let name = required_string(command, "sessionName")?;
        let mut matches = self
            .state
            .tabs
            .values()
            .filter(|tab| tab.browser_id == browser_id && tab.target_id == target_id);
        let tab = matches
            .next()
            .ok_or("operator_tab_close_target_missing")?
            .clone();
        if matches.next().is_some() {
            return Err("operator_tab_close_target_ambiguous".into());
        }
        let session = self
            .state
            .sessions
            .get(&tab.session_id)
            .filter(|session| session.name == name && session.browser_id == browser_id)
            .ok_or("operator_tab_close_binding_changed")?
            .clone();
        let now_ms = current_unix_ms();
        let mut physical = serde_json::Value::Null;
        let closed = self.manager()?.close_exact_tab_with(
            &session.id,
            &tab.id,
            now_ms,
            |effects, browser, target| {
                let response = effects.execute_command(
                    browser,
                    target,
                    &session.id,
                    &session.name,
                    command,
                )?;
                if response["success"] != true {
                    return Err(response["error"]
                        .as_str()
                        .unwrap_or("tab_close_effect_uncertain")
                        .to_string());
                }
                if response["data"]["targetId"] != target.target_id
                    || response["data"]["physicalTabClosed"] != true
                    || response["data"]["unrelatedTargetsPreserved"] != true
                    || !response["data"]["closed"].is_u64()
                    || !response["data"]["activeIndex"].is_u64()
                {
                    return Err("tab_close_effect_uncertain: exact physical receipt missing".into());
                }
                physical = response["data"].clone();
                Ok(())
            },
        )?;
        self.commit_state()?;
        // Preserve the existing tab_close numeric index fields. Managed owner
        // identities augment that receipt rather than changing their types.
        physical["source"] = serde_json::json!("managed-owner");
        physical["closedTabId"] = serde_json::json!(closed.closed_tab_id);
        physical["currentTabId"] = serde_json::json!(closed.current_tab_id);
        physical["browserClosed"] =
            serde_json::json!(!self.state.browsers.contains_key(browser_id));
        Ok(physical)
    }

    pub(crate) fn close_session(
        &mut self,
        session_id: &str,
        reason: SessionEndReason,
        ended_at_ms: u64,
    ) -> Result<CloseBrowserSessionResult, String> {
        let result = self
            .manager()?
            .close_session(session_id, reason, ended_at_ms)?;
        self.commit_state()?;
        Ok(result)
    }

    fn native_handoff_target(
        &self,
        id: &str,
        _now_ms: u64,
    ) -> Result<
        (
            agent_browser_service_model::RemoteViewTabHandoffTarget,
            String,
        ),
        String,
    > {
        self.state
            .remote_view_tab_handoffs
            .get(id)
            .ok_or("remote_view_tab_handoff_missing")
            .map_err(str::to_owned)
            .and_then(super::browser_session_remote_view::check_handoff_time)?;
        let target = agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, id)?;
        let digest = agent_browser_service_model::remote_view_native_target_digest(id, &target)?;
        Ok((target, digest))
    }

    fn refresh_native_observation_target(
        &mut self,
        id: &str,
        _now_ms: u64,
        digest: &str,
    ) -> Result<(), String> {
        let current = self.persistence.handoff_selection(id)?;
        let link = current
            .remote_view_tab_handoffs
            .get(id)
            .ok_or("remote_view_tab_handoff_missing")?;
        super::browser_session_remote_view::check_handoff_time(link)?;
        let target = agent_browser_service_model::resolve_remote_view_tab_handoff(&current, id)?;
        if Some(link) != self.state.remote_view_tab_handoffs.get(id)
            || agent_browser_service_model::remote_view_native_target_digest(id, &target)? != digest
        {
            return Err("remote_view_human_use_target_changed".into());
        }
        Ok(())
    }

    fn prepare_native_handoff_observation(
        &mut self,
        id: &str,
        now_ms: u64,
    ) -> Result<serde_json::Value, String> {
        self.prepare_native_observation_read(id, now_ms)
            .map(|(response, _)| response)
    }

    fn prepare_native_observation_read(
        &mut self,
        id: &str,
        now_ms: u64,
    ) -> Result<
        (
            serde_json::Value,
            Option<agent_browser_service_model::RemoteViewNativeHandoffUseRead>,
        ),
        String,
    > {
        use agent_browser_service_model::{
            RemoteViewNativeHandoffUseState, RemoteViewTabNativeObservation,
        };
        let (target, digest) = self.native_handoff_target(id, now_ms)?;
        let previous = self
            .state
            .remote_view_tab_handoffs
            .get(id)
            .and_then(|link| link.native_observation.clone());
        // The retained-use read already compares the current generation before
        // and after the provider request. Reuse that proof on a warm selection.
        let mut read_error = None;
        let mut expired = false;
        if let Some((binding, observation)) = previous
            .as_ref()
            .and_then(|binding| {
                binding
                    .observation
                    .as_ref()
                    .map(|observation| (binding, observation))
            })
            .filter(|(binding, observation)| {
                binding.target_digest == digest && binding.provider_target == observation.target
            })
        {
            let read = super::browser_session_reaper::timing::measure("retainedNativeUse", || {
                self.effects.read_retained_native_handoff_use(
                    &self.persisted_state,
                    &target,
                    observation,
                )
            });
            match read {
                Ok(read) => {
                    super::browser_session_reaper::timing::measure(
                        "refreshHandoffSelection",
                        || self.refresh_native_observation_target(id, now_ms, &digest),
                    )?;
                    if read.state != RemoteViewNativeHandoffUseState::Expired {
                        return Ok((
                            serde_json::json!({"handoffId":id,"tabId":target.tab.id,
                            "targetId":target.tab.target_id,"correlationId":observation.correlation_id,
                            "status":"native_use_pending"}),
                            Some(read),
                        ));
                    }
                    expired = true;
                }
                Err(error) => read_error = Some((binding.provider_target.clone(), error)),
            }
        }
        self.effects
            .begin_browser_operation(&self.persisted_state, &target.browser)?;
        let provider_target = self.effects.native_handoff_assignment_target(&target)?;
        self.refresh_native_observation_target(id, now_ms, &digest)?;
        if let Some((_, error)) =
            read_error.filter(|(old_target, _)| old_target == &provider_target)
        {
            return Err(error);
        }
        let replace = expired
            || previous.as_ref().is_none_or(|binding| {
                binding.target_digest != digest
                    || binding.provider_target != provider_target
                    || binding
                        .observation
                        .as_ref()
                        .is_some_and(|observation| observation.target != provider_target)
            });
        if replace {
            self.state
                .remote_view_tab_handoffs
                .get_mut(id)
                .ok_or("remote_view_tab_handoff_missing")?
                .native_observation = Some(RemoteViewTabNativeObservation {
                target_digest: digest.clone(),
                provider_target: provider_target.clone(),
                idempotency_key: uuid::Uuid::new_v4().to_string(),
                observation: None,
            });
            self.commit_state()?;
        }
        let binding = self
            .state
            .remote_view_tab_handoffs
            .get(id)
            .and_then(|link| link.native_observation.clone())
            .ok_or("remote_view_native_registration_missing")?;
        let observation = match binding.observation {
            Some(observation) => observation,
            None => {
                self.effects
                    .begin_browser_operation(&self.persisted_state, &target.browser)?;
                let observation = self.effects.register_native_handoff_observation(
                    &target,
                    &binding.provider_target,
                    &digest,
                    &binding.idempotency_key,
                )?;
                self.refresh_native_observation_target(id, now_ms, &digest)?;
                self.state
                    .remote_view_tab_handoffs
                    .get_mut(id)
                    .and_then(|link| link.native_observation.as_mut())
                    .ok_or("remote_view_native_registration_missing")?
                    .observation = Some(observation.clone());
                self.commit_state()?;
                observation
            }
        };
        Ok((
            serde_json::json!({"handoffId":id,"tabId":target.tab.id,"targetId":target.tab.target_id,"correlationId":observation.correlation_id,"status":"native_use_pending"}),
            None,
        ))
    }

    /// Successful-use facts come only from the private provider transport. The
    /// host joins current state again before native focus and one-time mutation.
    fn consume_native_handoff_use(
        &mut self,
        id: &str,
        now_ms: u64,
    ) -> Result<serde_json::Value, String> {
        self.consume_native_handoff_read(id, now_ms, None)
    }

    fn consume_native_handoff_read(
        &mut self,
        id: &str,
        now_ms: u64,
        prepared: Option<agent_browser_service_model::RemoteViewNativeHandoffUseRead>,
    ) -> Result<serde_json::Value, String> {
        use agent_browser_service_model::RemoteViewNativeHandoffUseState;
        let (target, digest) = self.native_handoff_target(id, now_ms)?;
        let binding = self
            .state
            .remote_view_tab_handoffs
            .get(id)
            .and_then(|link| link.native_observation.clone())
            .ok_or("remote_view_native_registration_missing")?;
        if binding.target_digest != digest {
            return Err("remote_view_human_use_target_changed".into());
        }
        let observation = binding
            .observation
            .as_ref()
            .ok_or("remote_view_native_registration_missing")?;
        if observation.target_digest != digest || observation.target != binding.provider_target {
            return Err("remote_view_human_use_target_changed".into());
        }
        let read = match prepared {
            Some(read) => read,
            None => self.effects.read_retained_native_handoff_use(
                &self.persisted_state,
                &target,
                observation,
            )?,
        };
        if read.state != RemoteViewNativeHandoffUseState::Used {
            self.refresh_native_observation_target(id, now_ms, &digest)?;
            return Ok(
                serde_json::json!({"handoffId":id,"tabId":target.tab.id,"status":if read.state == RemoteViewNativeHandoffUseState::Expired {"native_use_expired"} else {"native_use_pending"}}),
            );
        }
        if self.native_handoff_target(id, now_ms)?.1 != digest
            || self.persistence.load_session_state()? != self.persisted_state
        {
            return Err("remote_view_human_use_target_changed".into());
        }
        let used_at_ms = read
            .observation
            .used
            .as_ref()
            .ok_or("remote_view_human_use_evidence_invalid")?
            .recorded_at_ms;
        if !self.state.pending_human_tabs.contains_key(&target.tab.id)
            && self
                .state
                .tab_metadata
                .get(&target.tab.id)
                .is_some_and(|metadata| metadata.first_human_use_at_ms.is_some())
        {
            return Ok(
                serde_json::json!({"handoffId":id,"tabId":target.tab.id,"status":"human_use_already_confirmed"}),
            );
        }
        let activity_at_ms = used_at_ms.max(target.tab.last_activity_at_ms);
        let session_activity_at_ms = target.session.last_activity_at_ms;
        let session_expires_at_ms = target.session.expires_at_ms;
        self.manager()?.focus_browser(
            &target.browser.id,
            Some(&target.tab.target_id),
            activity_at_ms,
        )?;
        if let Some(session) = self.state.sessions.get_mut(&target.session.id) {
            session.last_activity_at_ms = session.last_activity_at_ms.max(session_activity_at_ms);
            session.expires_at_ms = session.expires_at_ms.max(session_expires_at_ms);
        }
        self.state.pending_human_tabs.remove(&target.tab.id);
        self.state
            .tab_metadata
            .entry(target.tab.id.clone())
            .or_default()
            .first_human_use_at_ms
            .get_or_insert(used_at_ms);
        let metadata = self.state.tab_metadata.get(&target.tab.id).cloned();
        let resume =
            super::browser_session_remote_view::handoff_resume_intent(&self.state, id, false)?;
        for link in self
            .state
            .remote_view_tab_handoffs
            .values_mut()
            .filter(|link| link.tab_id == target.tab.id && link.session_id == target.session.id)
        {
            link.resume
                .get_or_insert_with(|| resume.clone())
                .task_metadata = metadata.clone();
        }
        self.state
            .remote_view_tab_handoffs
            .get_mut(id)
            .and_then(|link| link.native_observation.as_mut())
            .ok_or("remote_view_native_registration_missing")?
            .observation = Some(read.observation);
        if let Err(error) = self.commit_state() {
            // A lost reply is successful only when the complete proposed
            // aggregate is already durable. Otherwise discard staged use so
            // Properties and a later retry retain the last published truth.
            if self
                .persistence
                .load_session_state()
                .is_ok_and(|state| state == self.state)
            {
                self.persisted_state = self.state.clone();
                // Exact publication readback includes the transaction's
                // activity release. Drop its stale process-local IDs too.
                self.effects.acknowledge_launch_publication();
            } else {
                self.state = self.persisted_state.clone();
                return Err(error);
            }
        }
        Ok(
            serde_json::json!({"handoffId":id,"tabId":target.tab.id,"status":"human_use_confirmed","usedAtMs":used_at_ms}),
        )
    }

    /// Renew the exact tab and task a person worked in. The caller has already
    /// validated the authenticated input; the owner rechecks its target here.
    /// This changes no focus, current tab, hold or first-use evidence.
    fn record_human_activity(
        &mut self,
        id: &str,
        expected_digest: &str,
        now_ms: u64,
    ) -> Result<serde_json::Value, String> {
        self.refresh_before_ordinary_command()?;
        let (target, digest) = self.native_handoff_target(id, now_ms)?;
        if digest != expected_digest {
            return Err("remote_view_human_use_target_changed".into());
        }
        self.effects
            .begin_browser_operation(&self.persisted_state, &target.browser)?;
        // Expiry restarts when the owner observes a new activity value, so a
        // clock that stepped back must still advance it.
        let next = |previous: u64| now_ms.max(previous.saturating_add(1));
        let activity_at_ms = next(target.tab.last_activity_at_ms);
        let session_at_ms = next(target.session.last_activity_at_ms);
        let session_expires_at_ms = session_at_ms
            .checked_add(self.manager_config.session_idle_timeout_ms)
            .ok_or("browser_session_expiry_exhausted")?;
        if let Some(tab) = self.state.tabs.get_mut(&target.tab.id) {
            tab.last_activity_at_ms = activity_at_ms;
        }
        if let Some(session) = self.state.sessions.get_mut(&target.session.id) {
            session.last_activity_at_ms = session_at_ms;
            session.expires_at_ms = session.expires_at_ms.max(session_expires_at_ms);
        }
        if let Err(error) = self.commit_state() {
            // The next command reloads the published state before it runs.
            self.state = self.persisted_state.clone();
            return Err(error);
        }
        Ok(serde_json::json!({"handoffId":id,"tabId":target.tab.id,
            "status":"human_activity_recorded","activityAtMs":activity_at_ms}))
    }

    fn reap_exact_phase(
        &mut self,
        revision: &mut OwnerRevision,
        now_ms: u64,
        qualified: bool,
        protected: &BTreeSet<String>,
    ) -> Result<ReapBrowserSessionsResult, String> {
        let mut manager = self.reaper_manager(revision, true)?;
        if qualified {
            manager.use_qualified_expiry();
        }
        let outcome = manager.reap_exact_task_tabs(now_ms, protected);
        self.commit_reap_changes()?;
        Ok(outcome)
    }

    fn reap_phase(
        &mut self,
        revision: &mut OwnerRevision,
        now_ms: u64,
        borrowed_only: bool,
        qualified: bool,
        protected: &BTreeSet<String>,
        exact: ReapBrowserSessionsResult,
    ) -> Result<ReapBrowserSessionsResult, String> {
        let manager = self.reaper_manager(revision, borrowed_only);
        let result = manager.and_then(|mut manager| {
            if qualified {
                manager.use_qualified_expiry();
            }
            if borrowed_only {
                manager.reap_borrowed_task_tabs(now_ms)
            } else {
                manager.reap_browser_maintenance(now_ms, protected, exact)
            }
        });
        match result.and_then(|result| {
            self.commit_reap_changes()?;
            Ok(result)
        }) {
            Ok(result) => Ok(result),
            Err(reason) => {
                // Restore only this phase. Earlier qualified task outcomes are
                // already durable; physical-effect journals/fences are retained.
                self.state = self
                    .persistence
                    .load_session_state()
                    .unwrap_or_else(|_| self.persisted_state.clone());
                self.persisted_state = self.state.clone();
                Err(reason)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn reap(&mut self, now_ms: u64) -> Result<ReapBrowserSessionsResult, String> {
        self.reap_at(now_ms, false, None)
    }

    fn reap_at(
        &mut self,
        now_ms: u64,
        qualified: bool,
        mut revision: OwnerRevision,
    ) -> Result<ReapBrowserSessionsResult, String> {
        // Borrowed targets have no Native operation journal to recover. Publish
        // their qualified outcomes before unrelated Native/viewer/profile work.
        super::browser_session_reaper::timing::stage("borrowedTabs");
        let mut result = self.reap_phase(
            &mut revision,
            now_ms,
            true,
            qualified,
            &BTreeSet::new(),
            ReapBrowserSessionsResult::default(),
        )?;
        let mut deferred_sessions: BTreeSet<String> = self
            .state
            .sessions
            .values()
            .filter(|session| {
                result
                    .deferred_browser_errors
                    .contains_key(&session.browser_id)
            })
            .map(|session| session.id.clone())
            .collect();
        // Borrowed tab expiry reports uncertain closes as exact holds.
        // Do not dispatch them again during the general expiry pass.
        deferred_sessions.extend(result.retention_holds.iter().filter_map(|hold| {
            self.state
                .tabs
                .get(&hold.target_id)
                .filter(|tab| hold.scope == "tab" && tab.browser_id == hold.browser_id)
                .map(|tab| tab.session_id.clone())
        }));
        // One handoff per pass bounds private transport work under the host
        // mutex. Refresh pending context through the owner, so a perpetual
        // public link does not depend on dashboard navigation for registration.
        super::browser_session_reaper::timing::stage("nativeHandoffUse");
        let retention_now = std::cell::OnceCell::new();
        let candidates = self
            .state
            .remote_view_tab_handoffs
            .values()
            .filter(|link| {
                (self.state.pending_human_tabs.contains_key(&link.tab_id)
                    || link
                        .native_observation
                        .as_ref()
                        .is_some_and(|binding| binding.observation.is_some()))
                    && self.state.tabs.contains_key(&link.tab_id)
                    && (self.state.pending_human_tabs.contains_key(&link.tab_id)
                        || self
                            .state
                            .tab_metadata
                            .get(&link.tab_id)
                            .is_none_or(|metadata| metadata.first_human_use_at_ms.is_none()))
                    && (link.expires_at_ms.is_none()
                        || link
                            .check_link_with_time(
                                retention_now
                                    .get_or_init(|| {
                                        crate::connection::stable_time::authority_now()
                                            .and_then(|reading| reading.service_origin())
                                            .ok()
                                    })
                                    .as_ref(),
                            )
                            .is_ok())
            })
            .map(|link| link.id.clone())
            .collect::<Vec<_>>();
        let mut observation_error = None;
        if !candidates.is_empty() {
            let id = &candidates[self.native_use_cursor % candidates.len()];
            self.native_use_cursor = self.native_use_cursor.wrapping_add(1);
            let id = id.clone();
            match self.prepare_native_observation_read(&id, now_ms) {
                Ok((_, Some(read))) if read.state == agent_browser_service_model::RemoteViewNativeHandoffUseState::Pending => {}
                Ok((_, read)) => {
                    if let Err(reason) = self.consume_native_handoff_read(&id, now_ms, read) {
                        observation_error = Some(reason);
                    }
                }
                Err(reason) if reason == "remote_view_native_observation_unsupported" => {}
                Err(reason) => observation_error = Some(reason),
            }
        }
        super::browser_session_reaper::timing::stage("exactTabExpiry");
        let exact = self.reap_exact_phase(&mut revision, now_ms, qualified, &deferred_sessions)?;
        super::browser_session_reaper::timing::stage("browserMaintenance");
        let maintenance = self.reap_phase(
            &mut revision,
            now_ms,
            false,
            qualified,
            &deferred_sessions,
            exact,
        )?;
        result.expired_tab_ids.extend(maintenance.expired_tab_ids);
        result
            .expired_session_ids
            .extend(maintenance.expired_session_ids);
        result
            .quota_evicted_session_ids
            .extend(maintenance.quota_evicted_session_ids);
        result
            .closed_browser_ids
            .extend(maintenance.closed_browser_ids);
        result
            .deleted_disposable_profile_ids
            .extend(maintenance.deleted_disposable_profile_ids);
        result
            .deferred_browser_errors
            .extend(maintenance.deferred_browser_errors);
        result.retention_holds.extend(maintenance.retention_holds);
        // A provider observation failure must remain visible, but cannot
        // starve unrelated eligible expiry. Existing manager/publication fences
        // still reject conflicting state before any cleanup is published.
        if let Some(reason) = observation_error {
            return Err(reason);
        }
        Ok(result)
    }

    /// Resolve a logical tab's provider grant. Issuance is not pixel readiness.
    /// An unresolved request keeps its durable key across host restart.
    pub(crate) fn resolve_tab_handoff_view(
        &mut self,
        handoff_id: &str,
        now_ms: u64,
    ) -> Result<agent_browser_service_model::RemoteViewApplicationViewIssuance, String> {
        self.refresh_before_ordinary_command()?;
        let retained =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff_id)?;
        self.require_explicit_hosted_recovery(&retained.browser.id)?;
        self.manager()?
            .recover_retained_browser(&retained.browser.id)?;
        self.commit_state()?;
        let target =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff_id)?;
        let record = self
            .state
            .remote_view_tab_handoffs
            .get_mut(handoff_id)
            .ok_or("remote_view_tab_handoff_missing")?;
        if record.view.is_none() {
            record.view = Some(agent_browser_service_model::RemoteViewTabView {
                idempotency_key: uuid::Uuid::new_v4().to_string(),
                issuance: None,
            });
            self.commit_state()?;
        }
        for attempt in 0..2 {
            let view = self
                .state
                .remote_view_tab_handoffs
                .get(handoff_id)
                .and_then(|record| record.view.clone())
                .ok_or("remote_view_tab_view_missing")?;
            self.effects.begin_operation(&self.persisted_state)?;
            let issuance = match self
                .effects
                .resolve_remote_view_tab_view(&target, &view, now_ms)
            {
                Ok(issuance) => issuance,
                Err(error) if error == "remote_view_tab_view_grant_terminal" && attempt == 0 => {
                    // A qualified retained expiry or durable provider terminal
                    // proof permits one replacement. Preserve issuance history
                    // and the durable handoff identity.
                    self.state
                        .remote_view_tab_handoffs
                        .get_mut(handoff_id)
                        .ok_or("remote_view_tab_handoff_missing")?
                        .view = Some(agent_browser_service_model::RemoteViewTabView {
                        idempotency_key: uuid::Uuid::new_v4().to_string(),
                        issuance: None,
                    });
                    self.commit_state()?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if view.issuance.as_ref() != Some(&issuance) {
                self.state
                    .remote_view_tab_handoffs
                    .get_mut(handoff_id)
                    .and_then(|record| record.view.as_mut())
                    .ok_or("remote_view_tab_view_missing")?
                    .issuance = Some(issuance.clone());
                self.commit_state()?;
            }
            return Ok(issuance);
        }
        Err("remote_view_tab_view_grant_terminal".into())
    }

    /// Join the addressed foreground tab to the provider's current transport.
    /// Ready means a qualified presentation route; viewer pixels/input require
    /// independent live acceptance after opening the authenticated handoff.
    fn qualify_tab_handoff_presentation(
        &mut self,
        handoff_id: &str,
        issuance: &agent_browser_service_model::RemoteViewApplicationViewIssuance,
        now_ms: u64,
    ) -> Result<(), String> {
        let configured = std::env::var("AGENT_BROWSER_REMOTE_VIEW_PUBLIC_ORIGIN")
            .map_err(|_| "remote_view_public_origin_missing")?;
        let origin = super::browser_session_remote_view::public_origin(&configured)?;
        let target =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff_id)?;
        self.focus_browser(&target.browser.id, Some(&target.tab.target_id), now_ms)?;
        let current =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff_id)?;
        self.effects.begin_operation(&self.persisted_state)?;
        let observation =
            self.effects
                .observe_remote_view_tab_view(&current, issuance, current_unix_ms())?;
        if observation.state
            != agent_browser_service_model::RemoteViewApplicationViewReadiness::Ready
        {
            return Err("remote_view_tab_transport_pending".into());
        }
        let observed_origin = observation
            .public_origin
            .as_deref()
            .ok_or("remote_view_public_origin_missing")?;
        if super::browser_session_remote_view::public_origin(observed_origin)? != origin {
            return Err("remote_view_public_origin_mismatch".into());
        }
        // Check the exact owned foreground window again after provider transport.
        self.focus_browser(
            &current.browser.id,
            Some(&current.tab.target_id),
            current_unix_ms(),
        )?;
        issuance
            .grant
            .validate_target(
                &observation.grant.request.target,
                &observation.grant.request.application,
                "remote_view",
                current_unix_ms(),
            )
            .map_err(|_| "remote_view_tab_view_issuance_invalid")?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn catalog(&self) -> &BrowserProfileCatalog {
        &self.catalog
    }

    pub(crate) fn state(&self) -> &BrowserSessionState {
        &self.state
    }

    pub(crate) fn reap_current(&mut self) -> Result<ReapBrowserSessionsResult, String> {
        super::browser_session_reaper::timing::stage("refreshState");
        let revision = self.persistence.owner_revision();
        self.refresh_before_ordinary_command()?;
        if self.state.browsers.is_empty() && self.state.disposable_profiles.is_empty() {
            return Ok(ReapBrowserSessionsResult::default());
        }
        super::browser_session_reaper::timing::stage("qualifyExpiry");
        let current = crate::connection::stable_time::authority_now()?.service_origin()?;
        self.state.observe_expiry_sources(&current);
        // Publish while the observation is fresh. Otherwise a click between
        // phases forces refresh to merge a dirty snapshot of the entire store.
        if !self.selection_projection
            && self.effects.pending_launch_intent().is_none()
            && self.effects.pending_idle_retirement_ids().is_empty()
            && self.effects.pending_browser_activity_ids().is_empty()
        {
            self.publish_expiry_observations()?;
        }
        self.reap_at(current.earliest_utc_ms, true, revision)
    }

    pub(crate) fn handle_command(&mut self, command: &serde_json::Value) -> serde_json::Value
    where
        E: ManagedBrowserCommandEffects,
    {
        let id = command
            .get("id")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        let admission = if command["action"]
            .as_str()
            .is_some_and(|action| action.starts_with("browser_session_"))
            && command.get("operatorSessionCloseProof").is_none()
            && command["action"] != "browser_session_profile_duplicate"
            && command["action"] != "browser_session_mode_convert"
            && command["action"] != "browser_session_build_select"
            && !(command["action"] == "browser_session_close" && command["scope"] == "browser")
        {
            super::browser_host_control::admit_command(None, None, command, false)
        } else {
            Ok(None)
        };
        let admission = match admission {
            Ok(value) => value,
            Err(error) => {
                let mut response = serde_json::json!({"id":id,"success":false,"error":error});
                super::service_failure::attach_public_failure(
                    &mut response,
                    command,
                    "managed_owner_admission",
                );
                return response;
            }
        };
        let mut result = self.handle_command_result(command);
        if let Some(admission) = admission {
            if let Err(error) = admission.finish(result.is_ok()) {
                result = Err(error);
            }
        }
        let mut response = match result {
            Ok(data) => serde_json::json!({ "id": id, "success": true, "data": data }),
            Err(error) => serde_json::json!({ "id": id, "success": false, "error": error }),
        };
        profile_duplicate_host::project_build_error(command, &mut response);
        super::service_failure::attach_public_failure(&mut response, command, "managed_owner");
        response
    }

    fn handle_command_result(
        &mut self,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String>
    where
        E: ManagedBrowserCommandEffects,
    {
        let action = command
            .get("action")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "browser_session_action_missing".to_string())?;
        if command.get("operatorSessionCloseProof").is_some() {
            super::stream::verify_session_close(command)?;
            self.refresh_before_ordinary_command()?;
            let session_id = required_string(command, "sessionId")?;
            let browser_id = required_string(command, "browserId")?;
            if self
                .state
                .sessions
                .get(session_id)
                .is_none_or(|s| s.browser_id != browser_id)
            {
                return Err("browser_lifecycle_target_changed".into());
            }
            let closed = self.close_session(
                session_id,
                SessionEndReason::ExplicitClose,
                current_unix_ms(),
            )?;
            return Ok(
                serde_json::json!({"closed":true,"sessionId":closed.session_id,
                "browserId":closed.browser_id,"disposition":session_close_disposition_name(closed.disposition),
                "taskRetained":false}),
            );
        }
        if action == "browser_session_workspace_expiry" {
            return self.workspace_tab_expiry(command);
        }
        if action == "browser_session_workspace_open" {
            return self.workspace_browser_launch(command);
        }
        if let Some(readback) = self.operation_request_readback(command)? {
            return Ok(readback);
        }
        if action == "browser_session_open" {
            self.verify_build_open_selection(command, false)?;
        }
        if action == "browser_session_build_select" {
            return self.browser_build_select(command);
        }
        if action == "browser_session_mode_convert" {
            self.refresh_before_ordinary_command()?;
            return self.mode_convert(command);
        }
        if action == "browser_session_profile_duplicate" {
            self.refresh_before_ordinary_command()?;
            if let Some(task_id) =
                optional_string(command, "sessionId").or_else(|| optional_string(command, "taskId"))
            {
                let task = self
                    .state
                    .sessions
                    .get(task_id)
                    .ok_or("profile_duplicate_task_missing")?;
                if optional_string(command, "sourceProfileId") != Some(task.profile_id.as_str())
                    || optional_string(command, "sessionName").is_some_and(|name| name != task.name)
                {
                    return Err("profile_duplicate_task_profile_conflict".into());
                }
            }
            // The owner operation presents its affected tasks and explicit
            // consequence choices before a close. It never changes human control.
            return self.profile_duplicate(command);
        }
        if action == "service_remote_view_handoff_resolve"
            && !(self.selection_projection && command["handoffOperation"] == "prepare_human")
        {
            // Nested hold publication validates the already selected tab under
            // its writer transaction. Independent handoff commands refresh here.
            // Handoff is an ordinary consumer of shared owner state too. Refresh
            // before policy checks or target selection, without replaying effects.
            self.refresh_before_ordinary_command()?;
        }
        // Whole-browser close has its own custody, peer and attribution checks.
        // An operator-authorized lifecycle close may end a human-held process.
        if !(action == "browser_session_close" && command["scope"] == "browser") {
            super::browser_host_control::check_state(&self.state, "", command)?;
        }
        if action.starts_with("browser_session_") && action != "browser_session_status" {
            self.refresh_before_ordinary_command()?;
        }
        if action == "browser_session_policy" {
            let result = super::browser_host_policy::apply(&mut self.state, command)?;
            self.commit_state()?;
            return Ok(result);
        }
        if action == "browser_session_reconnect" {
            let task = command["sessionId"]
                .as_str()
                .ok_or("browser_reconnect_session_id_required")?;
            // Metadata-only inspection must remain available if capacity policy
            // cannot currently be read or validated. Status never admits a request.
            let request_limit = if command["operation"] == "status" {
                0
            } else {
                self.persistence.reconnect_request_limit(task)?
            };
            let persistence = &mut self.persistence;
            let persisted = &mut self.persisted_state;
            let result = super::browser_host_reconnect::execute(
                &mut self.state,
                &self.catalog,
                &mut self.effects,
                command,
                request_limit,
                &mut |expected, next, effects| {
                    let intent = effects.pending_launch_intent();
                    let retirement = effects.pending_idle_retirement_ids();
                    persistence.publish_session_effects(
                        expected,
                        next,
                        intent.as_ref(),
                        &retirement,
                        &effects.pending_browser_activity_ids(),
                    )?;
                    *persisted = persistence.load_session_state()?;
                    effects.acknowledge_launch_publication();
                    effects.finish_idle_retirement_publication(&retirement)?;
                    Ok(())
                },
            );
            // Failed effects may already have published a pending intent. Adopt it
            // without clearing or replaying the retained uncertainty.
            self.state = self.persistence.load_session_state()?;
            self.persisted_state = self.state.clone();
            return result;
        }
        super::browser_host_reconnect::check_state(&self.state, "", command)?;
        super::browser_host_policy::check_state(&self.state, "", command)?;
        if command
            .get("leaveOpen")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err("browser_session_leave_open_invalid".into());
        }
        let now_ms = command
            .get("activityAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_else(current_unix_ms);
        match action {
            "service_remote_view_handoff_resolve" => {
                let handoff_id = required_string(command, "handoffId")?;
                if command["handoffOperation"] == "delete" {
                    // Revoke only the durable link. Tab lifetime and pending-human
                    // retention belong to the target, independent of this record.
                    self.state
                        .remote_view_tab_handoffs
                        .remove(handoff_id)
                        .ok_or("remote_view_tab_handoff_missing")?;
                    self.state.tab_lifetime_policy_sources.remove(handoff_id);
                    self.commit_state()?;
                    return Ok(serde_json::json!({"handoffId":handoff_id,"status":"deleted"}));
                }
                let link = self
                    .state
                    .remote_view_tab_handoffs
                    .get(handoff_id)
                    .ok_or("remote_view_tab_handoff_missing")?;
                if command["handoffOperation"] == "inspect" {
                    let validity = super::browser_session_remote_view::handoff_time(link);
                    let expired = validity
                        .as_ref()
                        .err()
                        .is_some_and(|error| error == "remote_view_handoff_expired");
                    let validity_error = validity.as_ref().err().cloned();
                    let time_recovery = validity_error.as_ref().map(|error| {
                        super::browser_session_remote_view::handoff_time_recovery(error, handoff_id)
                    });
                    let tab_lifetime = super::browser_session_store::BrowserSessionSqliteStore::describe_tab_lifetime(
                        &self.state, &link.tab_id, Some(link),
                    );
                    let task_metadata = self.state.tab_metadata.get(&link.tab_id).or_else(|| {
                        link.resume
                            .as_ref()
                            .and_then(|intent| intent.task_metadata.as_ref())
                    });
                    let retention_holds = self.state.tabs.get(&link.tab_id).map(|tab| {
                        let current = crate::connection::stable_time::authority_now()
                            .ok()
                            .and_then(|reading| reading.service_origin().ok());
                        super::browser_session_store::BrowserSessionSqliteStore::inspect_tab_retention(
                            &self.state, tab, current.as_ref()
                        )
                    }).unwrap_or_default();
                    return Ok(serde_json::json!({"handoffId":handoff_id,
                        "handoffUrl":format!("/remote-view/{handoff_id}"),
                        "createdAtMs":link.created_at_ms,"expiresAtMs":link.expires_at_ms,
                        "tabId":link.tab_id,"tabLifetime":tab_lifetime,"taskMetadata":task_metadata,
                        "retentionHolds":retention_holds,
                        "pendingHuman":self.state.pending_human_tabs.get(&link.tab_id).map(|hold| serde_json::json!({
                            "awaitingUse":true,"requestedAtMs":hold.requested_at_ms,"expiresAtMs":hold.expires_at_ms,
                            "retained":hold.expires_at_ms.is_none_or(|deadline| now_ms < deadline),
                        })),
                        "expired":if validity_error.is_none() || expired {serde_json::json!(expired)} else {serde_json::Value::Null},
                        "retentionTime":link.retention_time,"timeError":validity_error,"timeRecovery":time_recovery,
                        "status":if expired {"expired"} else if validity.is_err() {"time_unqualified"} else {"active"}}));
                }
                if command["handoffOperation"] == "set_link_lifetime" {
                    let ttl = command["ttlMs"]
                        .as_u64()
                        .ok_or("remote_view_handoff_ttl_invalid")?;
                    let origin = if ttl == 0 {
                        None
                    } else {
                        Some(crate::connection::stable_time::authority_now()?.service_origin()?)
                    };
                    let link = self
                        .state
                        .remote_view_tab_handoffs
                        .get_mut(handoff_id)
                        .ok_or("remote_view_tab_handoff_missing")?;
                    link.renew_link_lifetime(origin, ttl)?;
                    let response = serde_json::json!({"handoffId":handoff_id,"handoffUrl":format!("/remote-view/{handoff_id}"),
                        "status":"link_lifetime_updated","createdAtMs":link.created_at_ms,"expiresAtMs":link.expires_at_ms,"retentionTime":link.retention_time});
                    self.commit_state()?;
                    return Ok(response);
                }
                let retention_now = super::browser_session_remote_view::handoff_time(link)?;
                if command["handoffOperation"] == "prepare_human" {
                    let ttl = command["pendingHumanRetentionMs"]
                        .as_u64()
                        .ok_or("remote_view_pending_human_retention_invalid")?;
                    let expires_at_ms = if ttl == 0 {
                        None
                    } else {
                        Some(
                            now_ms
                                .checked_add(ttl)
                                .ok_or("remote_view_pending_human_retention_invalid")?,
                        )
                    };
                    let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    let hold = agent_browser_service_model::PendingHumanTabRetention {
                        handoff_id: handoff_id.to_string(),
                        requested_at_ms: now_ms,
                        expires_at_ms,
                    };
                    self.state
                        .pending_human_tabs
                        .insert(target.tab.id.clone(), hold.clone());
                    // A new hold requires a new native observation. Historical
                    // qualified use must not release another handoff attempt.
                    for link in self
                        .state
                        .remote_view_tab_handoffs
                        .values_mut()
                        .filter(|link| {
                            link.tab_id == target.tab.id && link.session_id == target.session.id
                        })
                    {
                        link.native_observation = None;
                    }
                    self.commit_state()?;
                    return Ok(
                        serde_json::json!({"handoffId":handoff_id,"tabId":target.tab.id,
                        "status":"pending_human","pendingHuman":hold}),
                    );
                }
                if command["handoffOperation"] == "prepare_native_use" {
                    let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    if command["expectedTabId"] != target.tab.id
                        || command["expectedTargetId"] != target.tab.target_id
                    {
                        return Err("remote_view_human_use_target_changed".into());
                    }
                    return self.prepare_native_handoff_observation(handoff_id, now_ms);
                }
                if command["handoffOperation"] == "confirm_human_use"
                    || command["handoffOperation"] == "observe_native_use"
                {
                    if command.get("humanUseEvidence").is_some() {
                        return Err("remote_view_human_use_evidence_invalid".into());
                    }
                    return self.consume_native_handoff_use(handoff_id, now_ms);
                }
                if command["handoffOperation"] == "record_human_activity" {
                    let digest = required_string(command, "expectedTargetDigest")?;
                    return self.record_human_activity(handoff_id, digest, now_ms);
                }
                if command["handoffOperation"] == "set_tab_lifetime" {
                    let ttl = command["tabInactivityMs"]
                        .as_u64()
                        .ok_or("browser_tab_lifetime_invalid")?;
                    let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    target
                        .tab
                        .last_activity_at_ms
                        .checked_add(ttl)
                        .ok_or("browser_tab_lifetime_invalid")?;
                    let pressure_inactivity_ms = match command.get("pressureInactivityMs") {
                        Some(value) => {
                            let duration = value
                                .as_u64()
                                .ok_or("browser_tab_pressure_lifetime_invalid")?;
                            target
                                .tab
                                .last_activity_at_ms
                                .checked_add(duration)
                                .ok_or("browser_tab_pressure_lifetime_invalid")?;
                            (duration != 0).then_some(duration)
                        }
                        None => self
                            .state
                            .tab_lifetimes
                            .get(&target.tab.id)
                            .and_then(|lifetime| lifetime.pressure_inactivity_ms),
                    };
                    let lifetime = agent_browser_service_model::BrowserTabLifetime {
                        inactivity_ms: (ttl != 0).then_some(ttl),
                        pressure_inactivity_ms,
                    };
                    let mut intent = super::browser_session_remote_view::handoff_resume_intent(
                        &self.state,
                        handoff_id,
                        false,
                    )?;
                    intent.tab_lifetime = Some(lifetime.clone());
                    self.state
                        .tab_lifetimes
                        .insert(target.tab.id.clone(), lifetime.clone());
                    for link in self
                        .state
                        .remote_view_tab_handoffs
                        .values_mut()
                        .filter(|link| link.tab_id == target.tab.id)
                    {
                        link.resume = Some(intent.clone());
                        self.state
                            .tab_lifetime_policy_sources
                            .insert(link.id.clone(), "explicit_tab_policy".to_owned());
                    }
                    self.commit_state()?;
                    return Ok(serde_json::json!({"handoffId":handoff_id,
                        "tabId":target.tab.id,"status":"tab_lifetime_updated",
                        "tabLifetime":lifetime}));
                }
                if command["handoffOperation"] == "extend" {
                    // Extension requires current validity. Explicit renewal above
                    // is the separate same-link repair for legacy/expired timing.
                    let ttl = command["ttlMs"]
                        .as_u64()
                        .ok_or("remote_view_handoff_ttl_invalid")?;
                    let link = self
                        .state
                        .remote_view_tab_handoffs
                        .get_mut(handoff_id)
                        .ok_or("remote_view_tab_handoff_missing")?;
                    if link.expires_at_ms.is_some() || link.created_at_ms.is_none() {
                        let origin = match retention_now {
                            Some(origin) => origin,
                            None => {
                                crate::connection::stable_time::authority_now()?.service_origin()?
                            }
                        };
                        link.extend_qualified_retention(origin, ttl)?;
                    }
                    let status = "link_extended";
                    let response = serde_json::json!({"handoffId":handoff_id,
                        "handoffUrl":format!("/remote-view/{handoff_id}"),
                        "status":status,"createdAtMs":link.created_at_ms,
                        "expiresAtMs":link.expires_at_ms});
                    self.commit_state()?;
                    return Ok(response);
                }
                let reopen = match command["handoffOperation"].as_str() {
                    Some("reopen") => Some(false),
                    Some("reopen_with_new_profile") => Some(true),
                    _ => None,
                };
                self.recreate_expired_handoff(handoff_id, now_ms, reopen, false)?;
                let reopening = self.state.remote_view_tab_handoffs[handoff_id]
                    .reopen
                    .is_some();
                let retained = agent_browser_service_model::resolve_remote_view_tab_handoff(
                    &self.state,
                    handoff_id,
                )?;
                if command["nativeDesktop"] == true
                    && reopen.is_none()
                    && !reopening
                    && self
                        .state
                        .profile_operation_ids
                        .contains_key(&retained.browser.profile_id)
                {
                    let connection = rusqlite::Connection::open_with_flags(
                        self.persistence.runtime_database_path()?,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .map_err(|_| "browser_handoff_mode_recovery_unconfirmed")?;
                    if let Some(operation) = browser_mode_host::pending_mode_handoff_proof(
                        &connection,
                        &self.state,
                        handoff_id,
                    )? {
                        return Ok(serde_json::json!({"handoffId":handoff_id,
                            "status":"mode_recovery", "modeRecovery":{"operationId":operation},
                            "operatorVisible":{"state":"not_ready","reason":"mode_operation_pending"}}));
                    }
                }
                self.effects
                    .begin_browser_operation(&self.persisted_state, &retained.browser)?;
                self.effects
                    .retain_live_browser_for_handoff(&self.persisted_state, &retained.browser)?;
                if command["nativeDesktop"] == true || reopen.is_some() || reopening {
                    self.refresh_before_ordinary_command()?;
                    let retained = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    // A durable human link may present the exact live original
                    // while mode conversion is pending. Reconnect must not advance
                    // that operation, close the browser, or launch its replacement.
                    // Absent or changed originals retain ordinary recovery fences.
                    if !self.effects.browser_is_live(&retained.browser)? {
                        self.recover_browser_for_command(&retained.browser.id, command)?;
                    }
                    let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    let focus = HandoffTiming::start("focus_and_window_readback");
                    self.focus_browser(&target.browser.id, Some(&target.tab.target_id), now_ms)?;
                    drop(focus);
                    let digest = agent_browser_service_model::remote_view_native_target_digest(
                        handoff_id, &target,
                    )?;
                    if !reopening
                        && super::browser_host_control::recovery_rebind_pending(
                            &target.browser.id,
                            handoff_id,
                            &digest,
                        )?
                    {
                        let mut reconciliation =
                            super::browser_host_control::reconcile_recovered_handoff(
                                &self.persistence.runtime_database_path()?,
                                &self.persisted_state,
                                handoff_id,
                                now_ms,
                            );
                        if reconciliation.as_ref().is_err_and(|reason| {
                            reason == "browser_handoff_recovery_publication_conflict"
                        }) {
                            // A different task can publish metadata between
                            // focus and this transaction. Re-read once, keeping
                            // the exact physical target and every owner fence.
                            self.refresh_before_ordinary_command()?;
                            let fresh =
                                agent_browser_service_model::resolve_remote_view_tab_handoff(
                                    &self.state,
                                    handoff_id,
                                )?;
                            if agent_browser_service_model::remote_view_native_target_digest(
                                handoff_id, &fresh,
                            )? != digest
                            {
                                return Err("browser_handoff_recovery_publication_conflict".into());
                            }
                            reconciliation =
                                super::browser_host_control::reconcile_recovered_handoff(
                                    &self.persistence.runtime_database_path()?,
                                    &self.persisted_state,
                                    handoff_id,
                                    now_ms,
                                );
                        }
                        match reconciliation {
                            Err(reason)
                                if reason == "browser_handoff_recovery_mapping_unrecorded" =>
                            {
                                self.reconstruct_unmapped_handoff(handoff_id, now_ms)?;
                            }
                            other => other?,
                        }
                    }
                    self.complete_handoff_reopen_interaction(handoff_id, now_ms)?;
                    let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                        &self.state,
                        handoff_id,
                    )?;
                    return Ok(serde_json::json!({
                        "handoffId":handoff_id, "status":"opened",
                        "createdAtMs":self.state.remote_view_tab_handoffs[handoff_id].created_at_ms,
                        "expiresAtMs":self.state.remote_view_tab_handoffs[handoff_id].expires_at_ms,
                        "browserId":target.browser.id, "sessionName":target.session.name,
                        "tabId":target.tab.id, "targetId":target.tab.target_id,
                        "operatorVisible":{"state":"ready","proofScope":"owned_browser_window"},
                    }));
                }
                let view = self.resolve_tab_handoff_view(handoff_id, now_ms)?;
                let qualification =
                    self.qualify_tab_handoff_presentation(handoff_id, &view, now_ms);
                let operator_visible = match qualification {
                    Ok(()) => {
                        serde_json::json!({"state":"ready","proofScope":"addressed_tab_owned_window_and_installed_transport"})
                    }
                    Err(reason) => serde_json::json!({"state":"pending","reason":reason}),
                };
                let ready = operator_visible["state"] == "ready";
                let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                    &self.state,
                    handoff_id,
                )?;
                Ok(serde_json::json!({
                    "handoffId": handoff_id,
                    "status": if ready { "opened" } else { "converging" },
                    "presentationState": view.presentation_state,
                    "readinessScope": view.readiness_scope,
                    "browserId": target.browser.id,
                    "sessionId": target.session.id,
                    "sessionName": target.session.name,
                    "tabId": target.tab.id,
                    "targetId": target.tab.target_id,
                    "operatorVisible": operator_visible,
                }))
            }
            "browser_session_open" => {
                let opened = self.open_request_from_command(command, now_ms)?;
                Ok(serde_json::json!({
                    "sessionId": opened.session_id,
                    "sessionName": opened.session_name,
                    "profileId": opened.profile_id,
                    "browserId": opened.browser_id,
                    "browserDisposition": format!("{:?}", opened.disposition).to_lowercase(),
                    "sessionDisposition": format!("{:?}", opened.session_disposition).to_lowercase(),
                }))
            }
            "browser_session_retention" => {
                let fields = [
                    "operation",
                    "claimId",
                    "ownerId",
                    "sessionId",
                    "browserId",
                    "browserPid",
                    "ttlMs",
                    "generation",
                ];
                let value = serde_json::Value::Object(
                    fields
                        .into_iter()
                        .filter_map(|key| {
                            command
                                .get(key)
                                .map(|value| (key.to_string(), value.clone()))
                        })
                        .collect(),
                );
                let request = serde_json::from_value::<
                    agent_browser_service_model::BrowserSessionRetentionRequest,
                >(value)
                .map_err(|_| "browser_retention_request_invalid")?;
                // Retention uses owner time, never caller-supplied activity timestamps.
                let (retention, popups, source) = self
                    .persistence
                    .session_admission_limits(&request.session_id)?;
                let receipt = self
                    .manager()?
                    .with_admission_limits(retention, popups, source)?
                    .retain_session(request, current_unix_ms())?;
                self.commit_state()?;
                serde_json::to_value(receipt)
                    .map_err(|_| "browser_retention_receipt_invalid".into())
            }
            "browser_session_close" => {
                let session_id = self.session_id_from_command(command)?;
                if let Some(browser_id) = optional_string(command, "browserId") {
                    if self
                        .state
                        .sessions
                        .get(&session_id)
                        .is_none_or(|session| session.browser_id != browser_id)
                    {
                        return Err("browser_lifecycle_target_changed".into());
                    }
                }
                let scope = command["scope"].as_str().unwrap_or("task");
                if scope == "browser" {
                    let before = self.state.clone();
                    let mut admission = None;
                    let result = super::browser_host_policy::close_browser_scope(
                        &before,
                        &session_id,
                        command,
                        || {
                            // Only admitted effects enter the flight journal. Known
                            // scope/attribution refusals remain undispatched.
                            let browser_id = &before.sessions[&session_id].browser_id;
                            admission = super::browser_host_control::admit_owned_browser_close(
                                browser_id,
                                command["id"].as_str().unwrap_or_default(),
                                command["actor"].as_str().unwrap_or_default(),
                                command["reason"].as_str().unwrap_or_default(),
                            )?;
                            let expected_browser = &before.browsers[browser_id];
                            let closed = self.manager()?.close_browser_scope(
                                &session_id,
                                expected_browser,
                                now_ms,
                            )?;
                            self.commit_state()?;
                            Ok(
                                serde_json::json!({"closed":true,"sessionId":closed.session_id,"browserId":closed.browser_id,
                            "disposition":session_close_disposition_name(closed.disposition)}),
                            )
                        },
                    );
                    if let Some(admission) = admission {
                        admission.finish(result.is_ok())?;
                    }
                    return result;
                }
                if scope != "task" {
                    return Err("browser_lifecycle_scope_invalid".into());
                }
                let preserve = match command.get("leaveOpen") {
                    Some(value) => value
                        .as_bool()
                        .ok_or("browser_session_leave_open_invalid")?,
                    None => self.state.leave_open_session_ids.contains(&session_id),
                };
                let closed = if preserve {
                    let result = self.manager()?.preserve_session(&session_id)?;
                    self.commit_state()?;
                    result
                } else {
                    self.close_session(&session_id, SessionEndReason::ExplicitClose, now_ms)?
                };
                Ok(serde_json::json!({
                    "closed": true,
                    "sessionId": closed.session_id,
                    "browserId": closed.browser_id,
                    "disposition": session_close_disposition_name(closed.disposition),
                    "taskRetained": preserve,
                }))
            }
            "browser_session_navigate" => {
                let opened = if optional_string(command, "sessionId").is_none() {
                    Some(self.open_request_from_command(command, now_ms)?)
                } else {
                    None
                };
                let session_id = optional_string(command, "sessionId")
                    .map(str::to_string)
                    .or_else(|| opened.as_ref().map(|result| result.session_id.clone()))
                    .ok_or_else(|| "browser_session_field_missing:sessionId".to_string())?;
                let url = required_string(command, "url")?;
                let navigation = if unattended_contacts_enrichment(command) {
                    validate_handoff_ttl(command, now_ms, &self.state.retention_policy)?;
                    let navigation = self.manager()?.navigate(&session_id, url, now_ms)?;
                    let tab = self.state.tabs[&navigation.tab_id].clone();
                    let session = self.state.sessions[&session_id].clone();
                    self.state
                        .tab_metadata
                        .entry(tab.id.clone())
                        .or_insert_with(|| capture_browser_task_metadata(command, &tab));
                    self.retain_ordinary_task_handoff(&session, &tab, command, now_ms)?;
                    self.retain_handoff_destination(&navigation.tab_id, url);
                    self.compact_navigation_history()?;
                    self.commit_state()?;
                    navigation
                } else {
                    self.navigate(&session_id, url, now_ms)?
                };
                Ok(serde_json::json!({
                    "sessionId": session_id,
                    "profileId": navigation.profile_id,
                    "browserId": navigation.browser_id,
                    "tabId": navigation.tab_id,
                    "targetId": navigation.target_id,
                    "url": navigation.url,
                    "visitedAtMs": navigation.visited_at_ms,
                }))
            }
            "browser_session_tab_new" => {
                let session_id = self.session_id_from_command(command)?;
                let tab = self.new_tab(&session_id, now_ms)?;
                let navigation = optional_string(command, "url")
                    .map(|url| self.navigate(&session_id, url, now_ms))
                    .transpose()?;
                Ok(serde_json::json!({
                    "sessionId": session_id,
                    "tabId": tab.tab_id,
                    "targetId": tab.target_id,
                    "source": "explicit_new",
                    "url": navigation.map(|record| record.url),
                }))
            }
            "browser_session_tab_close" => {
                let session_id = self.session_id_from_command(command)?;
                // A task client can bind its earlier selection across commands.
                // Reject a changed current tab before any physical close effect.
                if command.get("expectedTabId").is_some() {
                    let expected = required_string(command, "expectedTabId")?;
                    let current = self
                        .state
                        .sessions
                        .get(&session_id)
                        .and_then(|session| session.current_tab_id.as_deref());
                    if current != Some(expected) {
                        return Err("browser_session_tab_close_selection_changed".into());
                    }
                }
                let closed = self.close_current_tab(&session_id, now_ms)?;
                Ok(serde_json::json!({
                    "sessionId": session_id,
                    "closed": true,
                    "closedTabId": closed.closed_tab_id,
                    "currentTabId": closed.current_tab_id,
                }))
            }
            "browser_session_focus" => {
                let browser_id = required_string(command, "browserId")?;
                let focused =
                    self.focus_browser(browser_id, optional_string(command, "targetId"), now_ms)?;
                Ok(serde_json::json!({
                    "browserId": focused.browser_id,
                    "tabId": focused.tab_id,
                    "targetId": focused.target_id,
                    "focused": true,
                    "maximized": true,
                }))
            }
            "browser_session_reap" => {
                let reaped = self.reap_current()?;
                Ok(serde_json::json!({
                    "expiredSessionIds": reaped.expired_session_ids,
                    "expiredTabIds": reaped.expired_tab_ids,
                    "quotaEvictedSessionIds": reaped.quota_evicted_session_ids,
                    "closedBrowserIds": reaped.closed_browser_ids,
                    "deletedDisposableProfileIds": reaped.deleted_disposable_profile_ids,
                    "deferredBrowserErrors": reaped.deferred_browser_errors,
                    "retentionHolds": super::browser_session_reaper::public_retention_holds(&reaped.retention_holds),
                }))
            }
            "browser_session_status" => {
                let mut status = serde_json::to_value(self.state())
                    .map_err(|error| format!("browser_session_status_serialize_failed:{error}"))?;
                // Fingerprints belong to private persistence, never raw status.
                if let Some(object) = status.as_object_mut() {
                    object.remove("taskOperations");
                    object.remove("adoptedBrowserProcessIdentities");
                }
                Ok(status)
            }
            _ => Err(format!("browser_session_action_unsupported:{action}")),
        }
    }

    /// Start a new ordinary command from current durable state. This is not an
    /// effect retry: keep the adapter and all of its original-operation journals.
    /// Reconcile unpublished state through atomic publication; never retry an
    /// original effect or discard its launch/retirement/operation evidence.
    pub(super) fn refresh_before_ordinary_command(&mut self) -> Result<(), String> {
        // Sample before loading, so a commit during the read forces another one.
        let revision = self.persistence.owner_revision();
        if revision.is_some() && revision == self.refreshed_revision {
            return Ok(());
        }
        self.refreshed_revision = None;
        if self.apply_stored_changes()? {
            self.refreshed_revision = revision;
            return Ok(());
        }
        self.change_cursor = None;
        let cursor = self.persistence.change_cursor();
        let (current, catalog) = self.persistence.load_owner_snapshot()?;
        if current == self.persisted_state {
            self.catalog = catalog;
            self.refreshed_revision = revision;
            self.change_cursor = cursor.filter(|_| !self.selection_projection);
            return Ok(());
        }
        if self.state == self.persisted_state && self.effects.pending_launch_intent().is_some() {
            // A failed qualification left no logical delta to publish. Start
            // a new observation scope against the current snapshot; the durable
            // launch record still fences recovery of that exact replacement.
            self.effects.begin_operation(&current)?;
        }
        if self.state == self.persisted_state
            && self.effects.pending_launch_intent().is_none()
            && !self.effects.pending_idle_retirement_ids().is_empty()
        {
            // A peer may have completed our exact settled retirement. Read its
            // receipt before treating the cached ID as unpublished work. Never
            // discard a local state delta or an unresolved launch/effect.
            self.effects.acknowledge_completed_idle_retirements()?;
        }
        if self.state != self.persisted_state
            || self.effects.pending_launch_intent().is_some()
            || !self.effects.pending_idle_retirement_ids().is_empty()
        {
            self.catalog = catalog;
            self.commit_state()?;
            return Ok(());
        }
        current.retention_policy.validate()?;
        self.catalog = catalog;
        self.selection_projection = false;
        self.state = current.clone();
        self.persisted_state = current;
        self.refreshed_revision = revision;
        self.change_cursor = cursor;
        Ok(())
    }

    /// Bring the state up to date from the rows that changed since it was read.
    /// `false` needs the full read, which also settles any unpublished work.
    fn apply_stored_changes(&mut self) -> Result<bool, String> {
        let Some(cursor) = self.change_cursor else {
            return Ok(false);
        };
        if self.selection_projection
            || self.effects.pending_launch_intent().is_some()
            || !self.effects.pending_idle_retirement_ids().is_empty()
            || self.state != self.persisted_state
        {
            return Ok(false);
        }
        let Some(changes) = self.persistence.changes_since(cursor)? else {
            return Ok(false);
        };
        // A partly applied state is never kept: the full read replaces both.
        self.change_cursor = None;
        if !changes.apply(&mut self.state)? || !changes.apply(&mut self.persisted_state)? {
            return Ok(false);
        }
        self.state.retention_policy.validate()?;
        if let Some(catalog) = changes.catalog {
            self.catalog = catalog;
        }
        self.change_cursor = Some(changes.cursor);
        Ok(true)
    }

    /// The stored rows to replace when only activity times differ from the
    /// published state. `None` when anything else differs.
    fn activity_edits(&mut self) -> Result<Option<Vec<RowEdit>>, String> {
        use std::mem::take;
        // Compare everything else without cloning the state.
        let (sessions, tabs) = (take(&mut self.state.sessions), take(&mut self.state.tabs));
        let stored = (
            take(&mut self.persisted_state.sessions),
            take(&mut self.persisted_state.tabs),
        );
        let unchanged = self.state == self.persisted_state;
        self.state.sessions = sessions;
        self.state.tabs = tabs;
        (self.persisted_state.sessions, self.persisted_state.tabs) = stored;
        let (after, before) = (&self.state, &self.persisted_state);
        if !unchanged
            || !after.sessions.keys().eq(before.sessions.keys())
            || !after.tabs.keys().eq(before.tabs.keys())
        {
            return Ok(None);
        }
        let mut edits = Vec::new();
        for (next, previous) in after.sessions.values().zip(before.sessions.values()) {
            if next == previous {
                continue;
            }
            let mut only_times = previous.clone();
            only_times.last_activity_at_ms = next.last_activity_at_ms;
            only_times.expires_at_ms = next.expires_at_ms;
            if only_times != *next {
                return Ok(None);
            }
            edits.push(RowEdit {
                collection: "sessions",
                key: next.id.clone(),
                expected: Some(stored_json(previous)?),
                next: stored_json(next)?,
            });
        }
        for (next, previous) in after.tabs.values().zip(before.tabs.values()) {
            if next == previous {
                continue;
            }
            let mut only_times = previous.clone();
            only_times.last_activity_at_ms = next.last_activity_at_ms;
            if only_times != *next {
                return Ok(None);
            }
            edits.push(RowEdit {
                collection: "tabs",
                key: next.id.clone(),
                expected: Some(stored_json(previous)?),
                next: stored_json(next)?,
            });
        }
        Ok(Some(edits))
    }

    fn publish_pending_activity(&mut self) -> Result<(), String> {
        if self.state == self.persisted_state {
            return Ok(());
        }
        self.commit_state()
    }

    /// Record the action's outcome with the activity times it caused. The
    /// ordinary paths still finish both when this cannot.
    fn settle_managed_command(
        &mut self,
        command: &serde_json::Value,
        response: &serde_json::Value,
    ) -> Result<bool, String> {
        if command.get("taskOperationExpected").is_none()
            || self.selection_projection
            || self.effects.pending_launch_intent().is_some()
            || !self.effects.pending_idle_retirement_ids().is_empty()
        {
            return Ok(false);
        }
        let Some(edits) = self.activity_edits()? else {
            return Ok(false);
        };
        if !self
            .persistence
            .settle_task_operation(command, response, &edits, None)?
        {
            return Ok(false);
        }
        self.persisted_state
            .sessions
            .clone_from(&self.state.sessions);
        self.persisted_state.tabs.clone_from(&self.state.tabs);
        Ok(true)
    }

    /// Activity can wait for the outcome unless maintenance might meanwhile
    /// find the task idle. Half of its shortest lifetime leaves enough time.
    fn activity_can_wait(&self, session_id: &str, now_ms: u64) -> bool {
        let Some(session) = self.state.sessions.get(session_id) else {
            return false;
        };
        let Some(tab) = session
            .current_tab_id
            .as_ref()
            .and_then(|id| self.state.tabs.get(id))
        else {
            return false;
        };
        let shortest = self
            .state
            .tab_lifetimes
            .get(&tab.id)
            .into_iter()
            .flat_map(|lifetime| [lifetime.inactivity_ms, lifetime.pressure_inactivity_ms])
            .flatten()
            .chain([self.manager_config.session_idle_timeout_ms])
            .min()
            .unwrap_or_default();
        [session.last_activity_at_ms, tab.last_activity_at_ms]
            .iter()
            .all(|at| now_ms >= *at && now_ms - at < shortest / 2)
    }

    fn reaper_manager(
        &mut self,
        previous: &mut OwnerRevision,
        borrowed_only: bool,
    ) -> Result<BrowserSessionManager<'_, E>, String> {
        // Sample before loading. A concurrent commit during the read therefore
        // forces the next phase to refresh, even if this read already saw it.
        let revision = self.persistence.owner_revision();
        if revision.is_none() || revision != *previous || self.selection_projection {
            self.refresh_before_ordinary_command()?;
        }
        *previous = revision;
        if borrowed_only {
            self.effects
                .begin_borrowed_retirement_operation(&self.persisted_state)?;
        } else {
            self.effects.begin_operation(&self.persisted_state)?;
        }
        Ok(BrowserSessionManager::new(
            &mut self.state,
            &self.catalog,
            &mut self.effects,
            self.manager_config.clone(),
        ))
    }

    /// Selected-task work must not reconcile another profile's maintenance.
    fn session_manager(
        &mut self,
        session_id: &str,
    ) -> Result<BrowserSessionManager<'_, E>, String> {
        self.refresh_before_ordinary_command()?;
        let browser_id = self
            .state
            .sessions
            .get(session_id)
            .ok_or_else(|| format!("browser_session_not_found:{session_id}"))?
            .browser_id
            .clone();
        self.browser_manager(&browser_id)
    }

    fn browser_manager(
        &mut self,
        browser_id: &str,
    ) -> Result<BrowserSessionManager<'_, E>, String> {
        self.refresh_before_ordinary_command()?;
        let browser = self
            .state
            .browsers
            .get(browser_id)
            .ok_or("browser_session_browser_missing")?
            .clone();
        self.effects
            .begin_browser_operation(&self.persisted_state, &browser)?;
        Ok(BrowserSessionManager::new(
            &mut self.state,
            &self.catalog,
            &mut self.effects,
            self.manager_config.clone(),
        ))
    }

    fn manager(&mut self) -> Result<BrowserSessionManager<'_, E>, String> {
        self.refresh_before_ordinary_command()?;
        self.effects.begin_operation(&self.persisted_state)?;
        Ok(BrowserSessionManager::new(
            &mut self.state,
            &self.catalog,
            &mut self.effects,
            self.manager_config.clone(),
        ))
    }

    /// Host-selected loss policy never permits ordinary dispatch to relaunch.
    /// Explicit reconnect owns recovery and retains uncertain effects separately.
    fn require_explicit_hosted_recovery(&mut self, browser_id: &str) -> Result<(), String> {
        let hosted = self.state.host_bindings.keys().any(|id| {
            self.state
                .sessions
                .get(id)
                .is_some_and(|task| task.browser_id == browser_id)
        });
        if hosted {
            let browser = self
                .state
                .browsers
                .get(browser_id)
                .ok_or("browser_session_browser_missing")?;
            if !self.effects.browser_is_live(browser)? {
                return Err("browser_reconnect_explicit_required: observe loss and follow the app's report-only or explicit reopen policy".into());
            }
        }
        Ok(())
    }

    /// Attach or recover the exact recorded browser through its per-owner
    /// publication fence, independently of legacy installer metadata.
    fn recover_browser_for_command(
        &mut self,
        browser_id: &str,
        command: &serde_json::Value,
    ) -> Result<(), String>
    where
        E: ManagedBrowserCommandEffects,
    {
        if command.get("hostControlReturnObservation").is_some()
            && command["retainedTaskOnly"] == true
        {
            super::browser_host_control::check_state(&self.state, "", command)?;
            let browser = self
                .state
                .browsers
                .get(browser_id)
                .ok_or("browser_session_browser_missing")?;
            // Initialize only exact observation context, never ordinary
            // operation settlement or mode reconciliation, before reattachment.
            self.effects
                .begin_retained_observation(&self.persisted_state, browser)?;
            return if self.effects.browser_is_live(browser)? {
                Ok(())
            } else {
                Err("browser_control_fresh_observation_cannot_recover_browser".into())
            };
        }
        self.reconcile_pending_mode(browser_id)?;
        // Use the same publication and operation fence as manager recovery.
        let _ = self.browser_manager(browser_id)?;
        let browser = self
            .state
            .browsers
            .get(browser_id)
            .ok_or("browser_session_browser_missing")?
            .clone();
        if self.effects.browser_is_live(&browser)? {
            return Ok(());
        }
        if command["retainedTaskOnly"] == true {
            return Err("browser_task_transient_state_lost: observe current task and choose explicit recovery; unsaved page state is not reconstructed".into());
        }
        // Explicit return observation must never recover a different physical
        // browser, including while atomic return still retains human ownership.
        if (command["action"] == "url" && command["hostControlFreshObservation"] == true)
            || super::browser_host_control::read(browser_id)?.awaiting_observation
        {
            return Err("browser_control_fresh_observation_cannot_recover_browser".into());
        }
        self.require_explicit_hosted_recovery(browser_id)?;
        let profile = self
            .catalog
            .profiles
            .get(&browser.profile_id)
            .or_else(|| {
                self.state
                    .disposable_profiles
                    .get(&browser.profile_id)
                    .map(|row| &row.profile)
            })
            .ok_or("browser_session_recovery_profile_missing")?
            .clone();
        if let Some(published) = self.effects.reconcile_retained_browser_close(
            &self.persisted_state,
            &browser,
            &profile,
            command
                .get("activityAtMs")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_else(current_unix_ms),
        )? {
            // This is the original retirement's atomic publication, not a
            // competing writer or a synthetic change to task/control authority.
            if self.persistence.load_session_state()? != published {
                return Err("browser_session_idle_publication_conflict".into());
            }
            self.state = published.clone();
            self.persisted_state = published;
        }
        self.browser_manager(browser_id)?
            .recover_retained_browser(browser_id)?;
        self.commit_state()
    }

    fn compact_navigation_history(&mut self) -> Result<(), String> {
        self.state
            .compact_navigation_history(self.exact_url_history_maximum_bytes)?;
        Ok(())
    }

    fn commit_state(&mut self) -> Result<(), String> {
        self.publish_state(false)
    }

    fn commit_reap_changes(&mut self) -> Result<(), String> {
        self.publish_state(true)
    }

    /// A reaper observing recent input changes only the expiry clocks. Check
    /// the source rows in the same transaction so a peer click cannot be
    /// paired with an observation of an earlier activity generation.
    fn publish_expiry_observations(&mut self) -> Result<(), String> {
        if self.state.expiry_observations == self.persisted_state.expiry_observations {
            return Ok(());
        }
        let next = std::mem::take(&mut self.state.expiry_observations);
        let previous = std::mem::take(&mut self.persisted_state.expiry_observations);
        let only_observations = self.state == self.persisted_state;
        self.persisted_state.expiry_observations = previous;
        self.state.expiry_observations = next;
        let before = &self.persisted_state;
        let after = &self.state.expiry_observations;
        if !only_observations
            || before
                .expiry_observations
                .keys()
                .any(|key| !after.contains_key(key))
        {
            return Ok(());
        }
        let mut edits = Vec::new();
        for (key, observation) in after {
            let old = before.expiry_observations.get(key);
            if old == Some(observation) {
                continue;
            }
            let Some((scope, id)) = key.split_once(':') else {
                return Ok(());
            };
            let (collection, expected) = match scope {
                "session" if before.sessions.contains_key(id) => {
                    ("sessions", stored_json(&before.sessions[id])?)
                }
                "tab" if before.tabs.contains_key(id) => ("tabs", stored_json(&before.tabs[id])?),
                _ => return Ok(()),
            };
            edits.push(RowEdit {
                collection,
                key: id.to_owned(),
                next: expected.clone(),
                expected: Some(expected),
            });
            edits.push(RowEdit {
                collection: "expiryObservations",
                key: key.clone(),
                expected: old.map(stored_json).transpose()?,
                next: stored_json(observation)?,
            });
        }
        if self.persistence.publish_rows(&edits)? {
            self.persisted_state.expiry_observations.clone_from(after);
        } else if self.change_cursor.is_some()
            && self.persistence.change_cursor() != self.change_cursor
        {
            // A peer changed the source. Discard only the uncommitted clocks,
            // then refresh before considering expiry. A missing or mismatched
            // observation cannot expire a task.
            self.state
                .expiry_observations
                .clone_from(&before.expiry_observations);
            self.refreshed_revision = None;
            self.refresh_before_ordinary_command()?;
        }
        Ok(())
    }

    fn publish_state(&mut self, skip_empty_reap: bool) -> Result<(), String> {
        self.state
            .host_policies
            .retain_active_tasks(&self.state.sessions.keys().cloned().collect());
        let intent = self.effects.pending_launch_intent();
        let retirement_ids = self.effects.pending_idle_retirement_ids();
        let activity_ids = self.effects.pending_browser_activity_ids();
        let no_lifecycle_effects = intent.is_none() && retirement_ids.is_empty();
        // Each maintenance phase reads the current owner state before it runs.
        // With neither a logical change nor an effect to settle, there is no
        // publication. A later phase refreshes independently of this result.
        if skip_empty_reap
            && no_lifecycle_effects
            && activity_ids.is_empty()
            && self.state == self.persisted_state
        {
            return Ok(());
        }
        if self.selection_projection
            && no_lifecycle_effects
            && activity_ids.is_empty()
            && self
                .persistence
                .publish_selection_links(&self.persisted_state, &self.state)?
        {
            self.persisted_state.clone_from(&self.state);
            return Ok(());
        }
        if no_lifecycle_effects && activity_ids.is_empty() && !self.selection_projection {
            if let Some(edits) = self.activity_edits()? {
                if self.persistence.publish_rows(&edits)? {
                    self.persisted_state
                        .sessions
                        .clone_from(&self.state.sessions);
                    self.persisted_state.tabs.clone_from(&self.state.tabs);
                    return Ok(());
                }
            }
        }
        // Activity publication updates its separate custody document. With no
        // session or lifecycle change, the in-memory baseline stays valid.
        let activity_only =
            no_lifecycle_effects && self.state == self.persisted_state && !activity_ids.is_empty();
        self.persistence.publish_session_effects(
            &self.persisted_state,
            &self.state,
            intent.as_ref(),
            &retirement_ids,
            &activity_ids,
        )?;
        // Publication may move completed history into the same durable archive.
        // Adopt its exact active projection so the next CAS sees the same state.
        if !activity_only {
            self.change_cursor = self.persistence.change_cursor();
            self.state = self.persistence.load_session_state()?;
            self.selection_projection = false;
            self.persisted_state = self.state.clone();
        }
        self.effects.acknowledge_launch_publication();
        self.effects
            .finish_idle_retirement_publication(&retirement_ids)?;
        if intent.is_some() {
            super::browser_session_remote_view::request_pool_maintenance();
        }
        Ok(())
    }

    // Imported profiles can retain a symlink. Compare the physical directory
    // without rewriting the durable catalog or resolving relative paths.
    fn matches_profile_directory(stored: &str, canonical: &Path) -> bool {
        let stored = Path::new(stored);
        stored == canonical
            || (stored.is_absolute() && stored.canonicalize().is_ok_and(|path| path == canonical))
    }

    /// Register an explicitly selected profile path using the same identity
    /// checks for ordinary commands and remote-view opens.
    fn register_explicit_profile(&mut self, command: &serde_json::Value) -> Result<(), String> {
        if let (Some(id), Some(path)) = (
            optional_string(command, "runtimeProfile"),
            optional_string(command, "profile"),
        ) {
            if let Some(selector) = command.get("profileId") {
                let selector = selector
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .ok_or("browser_session_profile_selector_invalid")?;
                if selector != id {
                    return Err("browser_session_profile_selector_conflict".into());
                }
            }
            let path = Path::new(path);
            if !path.is_absolute() || !path.is_dir() {
                return Err("browser_session_explicit_profile_path_invalid".into());
            }
            let path = path
                .canonicalize()
                .map_err(|_| "browser_session_explicit_profile_path_invalid")?;
            if let Some(existing) = self.catalog.profiles.get(id) {
                if !Self::matches_profile_directory(&existing.user_data_dir, &path) {
                    return Err("browser_session_profile_selector_conflict".into());
                }
            } else {
                if self
                    .catalog
                    .profiles
                    .values()
                    .any(|profile| Self::matches_profile_directory(&profile.user_data_dir, &path))
                {
                    return Err("browser_session_profile_selector_conflict".into());
                }
                let original_catalog = self.catalog.clone();
                self.refreshed_revision = None;
                self.catalog.profiles.insert(
                    id.into(),
                    agent_browser_service_model::BrowserProfileCatalogEntry {
                        manual_login_url: None,
                        id: id.into(),
                        name: id.into(),
                        user_data_dir: path.to_string_lossy().into_owned(),
                        kind: agent_browser_service_model::BrowserProfileKind::Named,
                    },
                );
                self.persistence
                    .publish_profile_catalog(&original_catalog, &self.catalog)?;
            }
        }
        Ok(())
    }

    /// Launch posture belongs to the profile's current process. Never change
    /// it underneath another task or silently attach a debugging client.
    fn configure_profile_login(&mut self, command: &serde_json::Value) -> Result<(), String> {
        let explicit_manual = match command.get("manualLogin") {
            Some(serde_json::Value::Bool(value)) => Some(*value),
            Some(_) => return Err("browser_login_mode_invalid".into()),
            None => None,
        };
        let id = optional_string(command, "profileId")
            .or_else(|| optional_string(command, "runtimeProfile"));
        let Some(id) = id else {
            if explicit_manual == Some(true) {
                if !self.effects.admits_ordinary_sessions() {
                    return Err("manual_login_requires_native_remote_desktop".into());
                }
                reqwest::Url::parse(required_string(command, "url")?)
                    .map_err(|_| "manual_login_url_invalid")?;
            }
            return Ok(());
        };
        let profile = self
            .catalog
            .profiles
            .get(id)
            .ok_or("browser_session_profile_selector_unknown")?;
        let manual = explicit_manual.unwrap_or(profile.manual_login_url.is_some());
        if manual && command.get("attachment").is_some() {
            return Err("manual_login_requires_owned_browser".into());
        }
        if manual && !self.effects.admits_ordinary_sessions() {
            return Err("manual_login_requires_native_remote_desktop".into());
        }
        let requested_url = optional_string(command, "url").or_else(|| {
            if explicit_manual.is_none() {
                profile.manual_login_url.as_deref()
            } else {
                None
            }
        });
        if manual {
            reqwest::Url::parse(requested_url.ok_or("manual_login_url_required")?)
                .map_err(|_| "manual_login_url_invalid")?;
        }
        let session_name = required_string(command, "sessionName")?;
        for browser in self
            .state
            .browsers
            .values()
            .filter(|browser| browser.profile_id == id)
        {
            if browser.cdp_endpoint.is_empty() != manual {
                return Err("browser_login_mode_conflict: close the current profile task before changing login mode".into());
            }
            if manual
                && browser.active_session_ids.iter().any(|sid| {
                    self.state
                        .sessions
                        .get(sid)
                        .is_some_and(|session| session.name != session_name)
                })
            {
                return Err("manual_login_profile_in_use: reuse the original task key or close that login task".into());
            }
        }
        let url = if manual {
            // Replays retain the initial requested URL, not a claim about the
            // human's current location. They must not navigate the login again.
            profile
                .manual_login_url
                .clone()
                .filter(|_| {
                    self.state
                        .browsers
                        .values()
                        .any(|browser| browser.profile_id == id)
                })
                .or_else(|| requested_url.map(str::to_owned))
        } else {
            None
        };
        if profile.manual_login_url == url {
            return Ok(());
        }
        let expected = self.catalog.clone();
        let mut next = expected.clone();
        next.profiles
            .get_mut(id)
            .ok_or("browser_session_profile_selector_unknown")?
            .manual_login_url = url;
        self.persistence.publish_profile_catalog(&expected, &next)?;
        self.catalog = next;
        Ok(())
    }

    fn open_request_from_command(
        &mut self,
        command: &serde_json::Value,
        activity_at_ms: u64,
    ) -> Result<OpenBrowserSessionResult, String> {
        self.verify_build_open_selection(command, false)?;
        if command.get("attachment").is_some()
            && command
                .get("manualLogin")
                .is_some_and(|value| value != false)
        {
            return Err("manual_login_requires_owned_browser".into());
        }
        let hosted = command
            .get("hostBinding")
            .map(|value| {
                serde_json::from_value::<agent_browser_service_model::BrowserHostBinding>(
                    value.clone(),
                )
                .map_err(|_| "browser_host_binding_invalid".to_string())
            })
            .transpose()?;
        if let Some(binding) = &hosted {
            super::browser_host_context::validate_provider(binding)?;
            let host = super::browser_host_context::configured_host(binding)?;
            super::browser_host_policy::check_open(
                &self.state,
                binding,
                host.policy_defaults.as_ref(),
                command,
            )?;
        } else if command.get("taskPolicy").is_some() {
            return Err("browser_policy_hosted_task_required".into());
        }
        if let Some(attachment) = command.get("attachment") {
            let binding = hosted
                .as_ref()
                .ok_or("browser_attachment_host_binding_required")?;
            let request: agent_browser_service_model::BrowserAttachmentRequest =
                serde_json::from_value(attachment.clone())
                    .map_err(|_| "browser_attachment_invalid")?;
            request.validate()?;
            let profile_id = required_string(command, "profileId")?;
            let canonical = Path::new(&request.profile_path)
                .canonicalize()
                .map_err(|_| "browser_attachment_profile_unavailable")?;
            if canonical.to_str() != Some(request.profile_path.as_str()) {
                return Err("browser_attachment_profile_path_not_canonical".into());
            }
            if self
                .catalog
                .profiles
                .values()
                .any(|row| row.user_data_dir == request.profile_path && row.id != profile_id)
            {
                return Err(
                    "browser_attachment_profile_conflict: reuse the registered profile name".into(),
                );
            }
            let mut profile = self
                .catalog
                .profiles
                .get(profile_id)
                .cloned()
                .unwrap_or_else(|| agent_browser_service_model::BrowserProfileCatalogEntry {
                    manual_login_url: None,
                    id: profile_id.into(),
                    name: profile_id.into(),
                    user_data_dir: request.profile_path.clone(),
                    kind: agent_browser_service_model::BrowserProfileKind::Named,
                });
            if profile.user_data_dir != request.profile_path {
                return Err(
                    "browser_attachment_profile_conflict: retain the existing profile path".into(),
                );
            }
            // A successfully observed CDP attachment is explicit automation.
            // Clear any prior, closed manual process's launch posture only in
            // the existing atomic attachment/catalog publication below.
            profile.manual_login_url = None;
            self.effects.begin_operation(&self.persisted_state)?;
            let result = agent_browser_service_model::attach_app_browser_task(
                &mut self.state,
                &mut self.effects,
                &profile,
                required_string(command, "sessionName")?,
                binding,
                &request,
                activity_at_ms,
                self.manager_config.session_idle_timeout_ms,
            )?;
            if let Some(tab) = self
                .state
                .sessions
                .get(&result.session_id)
                .and_then(|task| task.current_tab_id.as_ref())
                .and_then(|id| self.state.tabs.get(id))
                .cloned()
            {
                if !self.state.tab_metadata.contains_key(&tab.id) {
                    self.state
                        .tab_metadata
                        .insert(tab.id.clone(), capture_browser_task_metadata(command, &tab));
                }
            }
            if let Some(attached_binding) =
                self.state.host_bindings.get(&result.session_id).cloned()
            {
                capture_host_policy_defaults(
                    &mut self.state,
                    &attached_binding.request,
                    &result.session_id,
                )?;
            }
            capture_task_policy(&mut self.state, &result.session_id, command)?;
            let mut next_catalog = self.catalog.clone();
            next_catalog.profiles.insert(profile.id.clone(), profile);
            // Publication must not expose an app profile before its borrowed
            // lifecycle fence. A failed transaction leaves both unchanged.
            if let Err(error) = self.persistence.publish_app_attachment(
                &self.persisted_state,
                &self.state,
                &self.catalog,
                &next_catalog,
            ) {
                self.state = self.persisted_state.clone();
                return Err(error);
            }
            let (published, catalog) = self.persistence.load_owner_snapshot()?;
            self.state = published.clone();
            self.persisted_state = published;
            self.catalog = catalog;
            return Ok(result);
        }
        self.register_explicit_profile(command)?;
        self.configure_profile_login(command)?;
        let session_name = required_string(command, "sessionName")?;
        if let Some(binding) = &hosted {
            for session in self
                .state
                .sessions
                .values()
                .filter(|session| session.name == session_name)
            {
                if let Some(current) = self.state.host_bindings.get(&session.id) {
                    if current.request != *binding {
                        return Err("browser_host_binding_changed: explicitly rebind the app before changing an existing task".into());
                    }
                }
            }
        }
        let request = if let Some(profile_id) = optional_string(command, "profileId") {
            OpenBrowserSession::exact_profile(session_name, profile_id, activity_at_ms)
        } else {
            let request = OpenBrowserSession::disposable(
                session_name,
                optional_string(command, "disposablePolicyId")
                    .unwrap_or(DEFAULT_DISPOSABLE_POLICY_ID),
                activity_at_ms,
            );
            if command
                .get("manualLogin")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                request.with_manual_login_url(required_string(command, "url")?)
            } else {
                request
            }
        };
        let request = if let Some(selection) = command.get("workspaceDisposableBuild") {
            let build = browser_build_selection::requested_build(selection, &[])?
                .ok_or("workspace_build_required")?;
            request.with_disposable_executable(build.path)
        } else {
            request
        };
        let request = if let Some(binding) = &hosted {
            request.with_placement(binding.placement.clone())
        } else {
            request
        };
        let opened =
            self.open_with_host_binding_policy(request, hosted, command.get("taskPolicy"))?;
        self.apply_leave_open_choice(&opened.session_id, command)?;
        self.verify_build_open_selection(command, true)?;
        Ok(opened)
    }

    /// Retain managed task identity and physical occupancy rather than claiming
    /// that an externally consumed browser's profile became available.
    fn apply_leave_open_choice(
        &mut self,
        session_id: &str,
        command: &serde_json::Value,
    ) -> Result<(), String> {
        match command.get("leaveOpen") {
            Some(serde_json::Value::Bool(true)) => {
                self.manager()?.preserve_session(session_id)?;
                self.commit_state()?;
            }
            Some(serde_json::Value::Bool(false)) => {
                self.manager()?;
                self.state.leave_open_session_ids.remove(session_id);
                self.commit_state()?;
            }
            Some(_) => return Err("browser_session_leave_open_invalid".into()),
            None => {}
        }
        Ok(())
    }

    fn session_id_from_command(&self, command: &serde_json::Value) -> Result<String, String> {
        if let Some(session_id) = optional_string(command, "sessionId") {
            return Ok(session_id.to_string());
        }
        let session_name = required_string(command, "sessionName")?;
        let profile_id = optional_string(command, "profileId");
        let matching_ids: Vec<&str> = self
            .state
            .sessions
            .values()
            .filter(|session| {
                session.name == session_name
                    && profile_id.is_none_or(|profile_id| session.profile_id == profile_id)
            })
            .map(|session| session.id.as_str())
            .collect();
        match matching_ids.as_slice() {
            [session_id] => Ok((*session_id).to_string()),
            [] => Err(format!("browser_session_not_found_by_name:{session_name}")),
            _ => Err(format!("browser_session_name_ambiguous:{session_name}")),
        }
    }
}

impl<P, E> BrowserSessionHost<P, E>
where
    P: BrowserSessionPersistence,
    E: BrowserSessionEffects + ManagedBrowserCommandEffects,
{
    /// Recreate automatic expiry or an explicitly reopened closed target through
    /// the ordinary no-replay protocol. A profile replacement is a separate choice.
    fn recreate_expired_handoff(
        &mut self,
        handoff_id: &str,
        now_ms: u64,
        choice: Option<bool>,
        reconstruct_unmapped: bool,
    ) -> Result<(), String> {
        if !reconstruct_unmapped
            && agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff_id)
                .is_ok()
        {
            return Ok(());
        }
        let mut link = self
            .state
            .remote_view_tab_handoffs
            .get(handoff_id)
            .ok_or("remote_view_tab_handoff_missing")?
            .clone();
        let pending_reopen = link
            .reopen
            .as_ref()
            .zip(link.recreation.as_ref())
            .is_some_and(|(saved, pending)| saved.request_id == pending.request_id);
        let explicit = choice.is_some() || pending_reopen;
        let intent = if explicit {
            super::browser_session_remote_view::handoff_resume_intent(
                &self.state,
                handoff_id,
                true,
            )?
        } else {
            super::browser_session_remote_view::handoff_resume_intent(
                &self.state,
                handoff_id,
                false,
            )?
        };
        if let Some(requested) = choice {
            if let Some(pending) = &link.recreation {
                if link.reopen.as_ref().is_none_or(|saved| {
                    saved.request_id != pending.request_id || saved.fresh_profile != requested
                }) {
                    return Err("remote_view_handoff_reopen_choice_conflict".into());
                }
            }
        }
        let fresh = if pending_reopen {
            link.reopen
                .as_ref()
                .is_some_and(|saved| saved.fresh_profile)
        } else {
            choice.unwrap_or(false)
        };
        if explicit {
            let profile = self.catalog.profiles.get(&intent.profile_id).or_else(|| {
                self.state
                    .disposable_profiles
                    .get(&intent.profile_id)
                    .map(|allocation| &allocation.profile)
            });
            let available =
                profile.is_some_and(|profile| Path::new(&profile.user_data_dir).is_dir());
            let fresh_allowed = intent
                .disposable_policy_id
                .as_ref()
                .is_some_and(|policy| self.catalog.disposable_policies.contains_key(policy));
            if !available && (!fresh || !fresh_allowed) {
                return Err(if !fresh && fresh_allowed && link.recreation.is_none() {
                    "remote_view_handoff_reopen_profile_replacement_required"
                } else {
                    "remote_view_handoff_resume_profile_unavailable"
                }
                .into());
            }
            if fresh && available {
                return Err("remote_view_handoff_reopen_profile_replacement_not_required".into());
            }
        }
        if explicit && !fresh {
            for browser in self
                .state
                .browsers
                .values()
                .filter(|browser| browser.profile_id == intent.profile_id)
            {
                super::browser_host_control::preflight_reopen(&browser.id, handoff_id)?;
            }
        }
        if link.recreation.is_none() {
            let request_id = uuid::Uuid::new_v4().to_string();
            link.resume = Some(intent.clone());
            link.recreation = Some(
                agent_browser_service_model::RemoteViewTabHandoffRecreation {
                    request_id: request_id.clone(),
                    requested_at_ms: now_ms,
                },
            );
            if choice.is_some() {
                link.reopen = Some(agent_browser_service_model::RemoteViewTabHandoffReopen {
                    request_id,
                    fresh_profile: fresh,
                    reopened_tab_id: None,
                });
            }
            self.state
                .remote_view_tab_handoffs
                .insert(handoff_id.to_owned(), link.clone());
            self.commit_state()?;
        }
        let pending = link
            .recreation
            .ok_or("remote_view_handoff_recreation_missing")?;
        let mut request = serde_json::json!({
            "id":pending.request_id, "tabRequestId":pending.request_id,
            "action":"tab_new", "activityAtMs":pending.requested_at_ms,
            "resumeHandoffId":handoff_id,
        });
        if !fresh
            && (self.catalog.profiles.contains_key(&intent.profile_id)
                || self
                    .state
                    .disposable_profiles
                    .contains_key(&intent.profile_id))
        {
            request["profileId"] = serde_json::json!(intent.profile_id);
        } else if let Some(policy) = intent.disposable_policy_id {
            request["disposablePolicyId"] = serde_json::json!(policy);
        } else {
            return Err("remote_view_handoff_resume_profile_unavailable".into());
        }
        if let Some(url) = intent.url {
            request["url"] = serde_json::json!(url);
        }
        let response = self.execute_managed_tab_new(&intent.session_name, &request)?;
        if response["success"] != true {
            return Err("remote_view_handoff_recreation_navigation_failed".into());
        }
        Ok(())
    }

    /// Repair an old publication by admitting a new exact target through the
    /// existing frozen reconstruction owner. Historical mapping stays absent.
    fn reconstruct_unmapped_handoff(&mut self, id: &str, now_ms: u64) -> Result<(), String> {
        let target = agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, id)?;
        super::browser_host_control::preflight_reopen(&target.browser.id, id)?;
        let connection = rusqlite::Connection::open(self.persistence.runtime_database_path()?)
            .map_err(|_| "browser_handoff_reconstruction_custody_unconfirmed")?;
        super::browser_launch_custody_store::qualify_unmapped_handoff_reconstruction(
            &connection,
            &self.persisted_state,
            id,
        )?;
        let intent =
            super::browser_session_remote_view::handoff_resume_intent(&self.state, id, false)?;
        if intent.url.is_none() {
            return Err("browser_handoff_reconstruction_destination_unavailable".into());
        }
        self.recreate_expired_handoff(id, now_ms, Some(false), true)?;
        let target = agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, id)?;
        self.focus_browser(&target.browser.id, Some(&target.tab.target_id), now_ms)?;
        Ok(())
    }

    /// Finish only the published exact target's renewed human invitation.
    /// Keeping the choice until this commit makes interruption safe to retry.
    fn complete_handoff_reopen_interaction(&mut self, id: &str, now_ms: u64) -> Result<(), String> {
        let Some(choice) = self
            .state
            .remote_view_tab_handoffs
            .get(id)
            .and_then(|link| link.reopen.clone())
        else {
            return Ok(());
        };
        let target = agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, id)?;
        if choice.reopened_tab_id.as_deref() != Some(target.tab.id.as_str()) {
            return Err("remote_view_handoff_reopen_target_unpublished".into());
        }
        let digest = agent_browser_service_model::remote_view_native_target_digest(id, &target)?;
        super::browser_host_control::begin_reopened_handoff(
            &target.browser.id,
            id,
            &digest,
            &choice.request_id,
        )?;
        // The viewer needs a current private context in addition to cooperative
        // ownership. Keep the choice until that binding is durably prepared.
        self.prepare_native_handoff_observation(id, now_ms)?;
        self.state
            .remote_view_tab_handoffs
            .get_mut(id)
            .ok_or("remote_view_tab_handoff_missing")?
            .reopen = None;
        self.commit_state()?;
        Ok(())
    }

    /// Admit ordinary requests through the configured Remote View owner, or
    /// route to an existing managed session. Only unconfigured, unowned lanes
    /// return None for legacy routing. Retained idle browsers recover through
    /// the existing fenced owner before refreshing or executing a tab command.
    /// Explicit humanHandoff commands prepare a configured pending tab hold;
    /// AGENT_BROWSER_PENDING_HUMAN_RETENTION_MS supplies the default maximum.
    /// Prepare a durable native handoff for an existing task without a URL,
    /// navigation, new task admission, or replacement of original provenance.
    fn prepare_existing_task_handoff(
        &mut self,
        name: &str,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let started = std::time::Instant::now();
        let now_ms = current_unix_ms();
        let mut focus = command.clone();
        focus["action"] = serde_json::json!("view_focus");
        focus["operatorFocus"] = serde_json::json!(true);
        focus["existingDesktopSelection"] = serde_json::json!(true);
        use super::service_store::LockedServiceStateRepository;
        super::stream::verify_operator_focus(
            &LockedServiceStateRepository::default_json()?.load_operator_focus_context(&focus)?,
            &focus,
        )?;
        let proof_checked = started.elapsed();
        let browser_id = required_string(command, "browserId")?;
        let target_id = required_string(command, "targetId")?;
        let tab = self
            .state
            .tabs
            .values()
            .find(|tab| tab.browser_id == browser_id && tab.target_id == target_id)
            .ok_or("operator_focus_target_missing")?
            .clone();
        let session = self
            .state
            .sessions
            .get(&tab.session_id)
            .ok_or("operator_focus_session_missing")?
            .clone();
        if session.name != name {
            return Err("operator_focus_binding_changed".into());
        }
        validate_handoff_ttl(command, now_ms, &self.state.retention_policy)?;
        let ttl = pending_human_retention(command)?;
        let browser = self
            .state
            .browsers
            .get(browser_id)
            .ok_or("operator_focus_browser_missing")?
            .clone();
        let target_resolved = started.elapsed();
        self.effects
            .begin_browser_operation(&self.persisted_state, &browser)?;
        let operation_begun = started.elapsed();
        self.effects
            .retain_live_browser_for_handoff(&self.persisted_state, &browser)?;
        let browser_retained = started.elapsed();
        let mut link = self.retain_ordinary_task_handoff(&session, &tab, command, now_ms)?;
        let id = link.id.clone();
        if let Some(ttl) = command
            .get("handoffTtlMs")
            .and_then(serde_json::Value::as_u64)
        {
            if link.expires_at_ms.is_some() {
                let origin = crate::connection::stable_time::authority_now()?.service_origin()?;
                link.extend_qualified_retention(origin, ttl)?;
                self.state
                    .remote_view_tab_handoffs
                    .insert(id.clone(), link.clone());
            }
        }
        let link_retained = started.elapsed();
        // Reselecting an existing tab normally leaves its durable link unchanged.
        if self.state != self.persisted_state
            || self.effects.pending_launch_intent().is_some()
            || !self.effects.pending_idle_retirement_ids().is_empty()
            || !self.effects.pending_browser_activity_ids().is_empty()
        {
            self.commit_state()?;
        }
        let changes_committed = started.elapsed();
        let unused = self
            .state
            .tab_metadata
            .get(&tab.id)
            .is_none_or(|metadata| metadata.first_human_use_at_ms.is_none());
        if unused && !self.state.pending_human_tabs.contains_key(&tab.id) {
            if let Some(ttl) = ttl {
                self.handle_command_result(&serde_json::json!({"action":"service_remote_view_handoff_resolve",
                    "handoffId":id,"handoffOperation":"prepare_human","pendingHumanRetentionMs":ttl,"activityAtMs":now_ms}))?;
            }
        }
        let link_prepared = started.elapsed();
        self.prepare_native_handoff_observation(&id, now_ms)?;
        let observation_prepared = started.elapsed();
        let selected = self.execute_operator_focus(&focus)?;
        if selected["success"] != true {
            return Ok(selected);
        }
        let mut result = serde_json::json!({"id":command["id"],"success":true,
            "data":{"handoffPrepared":true,"tabNavigation":false},
            "browserSession":{"browserId":browser_id,"profileId":session.profile_id,
                "sessionId":session.id,"sessionName":session.name,"tabId":tab.id,"targetId":tab.target_id,
                "handoffId":id,"handoffUrl":format!("/remote-view/{id}"),
                "handoffCreatedAtMs":link.created_at_ms,"handoffExpiresAtMs":link.expires_at_ms},
            "presentationState":"native_desktop","operatorVisible":{"state":"ready","proofScope":"owned_browser_window"}});
        if command["focusTiming"] == true || std::env::var_os("AGENT_BROWSER_DEBUG").is_some() {
            result["browserSession"]["selectionStagesMs"] = serde_json::json!({
                "runtimeSnapshotReads":selected["runtimeSnapshotReads"],
                "focusStages":selected["focusStagesMs"],
                "prepareLinkStagesMs":{
                    "verifyProof":proof_checked.as_millis(),
                    "resolveAndBegin":(operation_begun-proof_checked).as_millis(),
                    "resolveTarget":(target_resolved-proof_checked).as_millis(),
                    "beginOperation":(operation_begun-target_resolved).as_millis(),
                    "retainBrowser":(browser_retained-operation_begun).as_millis(),
                    "retainLink":(link_retained-browser_retained).as_millis(),
                    "commitIfChanged":(changes_committed-link_retained).as_millis(),
                    "prepareHumanIfNeeded":(link_prepared-changes_committed).as_millis(),
                },
                "prepareLink":link_prepared.as_millis(),
                "prepareObservation":(observation_prepared-link_prepared).as_millis(),
                "focus":(started.elapsed()-observation_prepared).as_millis(),
            });
        }
        Ok(result)
    }

    /// Keep signed operator focus separate from agent child custody. The runtime
    /// rechecks the proof under the desktop effect fence before any tab switch.
    pub(crate) fn execute_operator_focus(
        &mut self,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if command["action"] != "view_focus" || command["operatorFocus"] != true {
            return Err("operator_focus_action_mismatch".into());
        }
        let browser_id = required_string(command, "browserId")?;
        let target_id = required_string(command, "targetId")?;
        let name = required_string(command, "sessionName")?;
        let browser = self
            .state
            .browsers
            .get(browser_id)
            .ok_or("operator_focus_browser_missing")?
            .clone();
        let mut matching = self
            .state
            .tabs
            .values()
            .filter(|tab| tab.browser_id == browser_id && tab.target_id == target_id);
        let tab = matching
            .next()
            .ok_or("operator_focus_target_missing")?
            .clone();
        if matching.next().is_some() {
            return Err("operator_focus_target_ambiguous".into());
        }
        let session = self
            .state
            .sessions
            .get(&tab.session_id)
            .ok_or("operator_focus_session_missing")?
            .clone();
        let started = std::time::Instant::now();
        let current = self.persistence.focus_ownership()?;
        let ownership = started.elapsed();
        if session.name != name
            || session.browser_id != browser.id
            || !super::browser_session_store::same_focus_binding(&current, &self.state, &tab)
            || current.idle_closed_browsers.contains_key(&browser.id)
        {
            return Err("operator_focus_binding_changed".into());
        }
        self.effects
            .begin_browser_operation(&self.persisted_state, &browser)?;
        let begin = started.elapsed();
        // Restart keeps the owned process but drops its in-memory CDP manager.
        // Reattach by exact recorded identity without launching a replacement.
        if !self.effects.browser_is_live(&browser)? {
            return Err("operator_focus_browser_unavailable".into());
        }
        let live = started.elapsed();
        let mut response =
            self.effects
                .execute_command(&browser, &tab, &session.id, &session.name, command)?;
        let executed = started.elapsed();
        if !self.effects.pending_browser_activity_ids().is_empty() {
            self.commit_state()?;
        }
        if command["focusTiming"] == true || std::env::var_os("AGENT_BROWSER_DEBUG").is_some() {
            response["focusStagesMs"] = serde_json::json!({
                "ownership":ownership.as_millis(), "beginOperation":(begin-ownership).as_millis(),
                "browserLive":(live-begin).as_millis(), "dispatch":(executed-live).as_millis(),
                "publishActivity":(started.elapsed()-executed).as_millis(),
                "windowFocusUs":response["data"]["windowFocusUs"],
            });
        }
        Ok(response)
    }

    pub(crate) fn execute_managed_command(
        &mut self,
        session_name: &str,
        command: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        self.execute_with_activity(session_name, command, None)
    }

    /// A sealed page action already has a current tab. Keep its two
    /// timestamps outside the cache until settlement, including across
    /// unrelated metadata and handoff commits before input.
    fn stage_page_activity(
        &mut self,
        id: &str,
        now_ms: u64,
        edits: &mut Vec<RowEdit>,
    ) -> Result<String, String> {
        self.session_manager(id)?;
        let session = self
            .state
            .sessions
            .get(id)
            .ok_or("browser_session_missing_during_tab_refresh")?;
        let tab = session
            .current_tab_id
            .as_ref()
            .and_then(|key| self.state.tabs.get(key))
            .ok_or("browser_session_current_tab_missing")?;
        let mut updated = session.clone();
        updated.last_activity_at_ms = now_ms;
        updated.expires_at_ms = now_ms
            .checked_add(self.manager_config.session_idle_timeout_ms)
            .ok_or("browser_session_expiry_exhausted")?;
        let mut touched = tab.clone();
        touched.last_activity_at_ms = now_ms;
        let rows = [
            RowEdit {
                collection: "sessions",
                key: id.into(),
                expected: Some(stored_json(session)?),
                next: stored_json(&updated)?,
            },
            RowEdit {
                collection: "tabs",
                key: tab.id.clone(),
                expected: Some(stored_json(tab)?),
                next: stored_json(&touched)?,
            },
        ];
        edits.extend(rows);
        Ok(tab.id.clone())
    }

    fn execute_with_activity(
        &mut self,
        session_name: &str,
        command: &serde_json::Value,
        activity: Option<&mut Vec<RowEdit>>,
    ) -> Result<Option<serde_json::Value>, String> {
        self.refresh_before_ordinary_command()?;
        let mut prepared = command.clone();
        super::browser_host_policy::prepare_command(&self.state, session_name, &mut prepared)?;
        let command = &prepared;
        let exact_task_id = self.exact_task_selector(session_name, command)?;
        super::browser_task_operations::check_expected(&self.state, command)?;
        let return_observation = command.get("hostControlReturnObservation").is_some()
            && command["retainedTaskOnly"] == true;
        if return_observation {
            // Validate the signature and exact retained target before allowing
            // this read past a pending lifecycle operation. Ordinary work stays fenced.
            super::browser_host_control::check_state(&self.state, session_name, command)?;
        } else {
            for task in
                self.state.sessions.values().filter(|task| {
                    exact_task_id.map_or(task.name == session_name, |id| task.id == id)
                })
            {
                if let Some(operation) = self.state.profile_operation_ids.get(&task.profile_id) {
                    return Err(format!("browser_profile_operation_pending:{operation}:inspect or cancel the owner operation before page actions"));
                }
            }

            super::browser_host_control::check_state(&self.state, session_name, command)?;
        }
        super::browser_host_reconnect::check_state(&self.state, session_name, command)?;
        super::browser_host_policy::check_state(&self.state, session_name, command)?;
        if matches!(
            command["action"].as_str(),
            Some("native_input" | "native_capture" | "native_paste_target")
        ) {
            return self.execute_native_task(session_name, command);
        }
        let pending_human_ttl = pending_human_retention(command)?;
        if command
            .get("leaveOpen")
            .is_some_and(|value| !value.is_boolean())
        {
            return Err("browser_session_leave_open_invalid".into());
        }
        validate_handoff_ttl(
            command,
            command
                .get("activityAtMs")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_else(current_unix_ms),
            &self.state.retention_policy,
        )?;
        self.register_explicit_profile(command)?;
        let automatic = self.effects.admits_ordinary_sessions();
        // Existing managed tasks need the same owned, replayable tab operation
        // even when this host has no ordinary presentation provider configured.
        let existing_task = self
            .state
            .sessions
            .values()
            .any(|task| task.name == session_name);
        // Last-task closure must not turn a retained creation replay into a
        // fresh fallback launch. The existing validator owns identity conflicts,
        // uncertain outcomes and closed-target rejection.
        let retained_tab_request = command
            .get("tabRequestId")
            .or_else(|| command.get("id"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|id| self.state.managed_tab_requests.contains_key(id));
        if (automatic || existing_task || retained_tab_request) && command["action"] == "tab_new" {
            return self
                .execute_managed_tab_new(session_name, command)
                .map(Some);
        }
        if automatic
            && command.get("action").and_then(serde_json::Value::as_str) == Some("navigate")
        {
            required_string(command, "url")?;
        }
        let requested_profile = if automatic {
            self.ordinary_profile_selector(command)?
        } else {
            optional_string(command, "profileId")
                .or_else(|| optional_string(command, "runtimeProfile"))
                .map(str::to_string)
        };
        let profile_id = requested_profile.as_deref();
        let now_ms = command
            .get("activityAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_else(current_unix_ms);
        let matching_ids = self
            .state
            .sessions
            .values()
            .filter(|session| {
                session.name == session_name
                    && exact_task_id.is_none_or(|id| session.id == id)
                    && profile_id.is_none_or(|profile_id| session.profile_id == profile_id)
            })
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        if matching_ids.is_empty()
            || (command.get("manualLogin").is_some() && command["action"] == "navigate")
        {
            let mut posture = command.clone();
            posture["sessionName"] = serde_json::json!(session_name);
            if let Some(profile_id) = profile_id {
                posture["profileId"] = serde_json::json!(profile_id);
            }
            self.configure_profile_login(&posture)?;
        }
        let session_id = match matching_ids.as_slice() {
            [] if automatic && exact_task_id.is_none() => {
                if self.state.managed_tab_requests.values().any(|request| {
                    request.response.is_none() && request.session_name == session_name
                }) {
                    return Err("browser_session_tab_creation_readback_required".into());
                }
                let request = match profile_id {
                    Some(profile_id) if self.state.disposable_profiles.contains_key(profile_id) => {
                        OpenBrowserSession::existing_disposable(session_name, profile_id, now_ms)
                    }
                    Some(profile_id) => {
                        OpenBrowserSession::exact_profile(session_name, profile_id, now_ms)
                    }
                    None => OpenBrowserSession::disposable(
                        session_name,
                        optional_string(command, "disposablePolicyId")
                            .unwrap_or(DEFAULT_DISPOSABLE_POLICY_ID),
                        now_ms,
                    ),
                };
                self.open(request)?.session_id
            }
            [] if exact_task_id.is_some() => {
                return Err("browser_session_exact_selector_conflict".into());
            }
            [] => return Ok(None),
            [session_id] => session_id.clone(),
            _ => return Err(format!("browser_session_name_ambiguous:{session_name}")),
        };
        let browser_id = self
            .state
            .sessions
            .get(&session_id)
            .ok_or_else(|| format!("browser_session_not_found:{session_id}"))?
            .browser_id
            .clone();
        if self
            .state
            .browsers
            .get(&browser_id)
            .is_some_and(|browser| browser.cdp_endpoint.is_empty())
        {
            let profile_id = &self.state.sessions[&session_id].profile_id;
            let allowed = command["observeChildTabs"] != true
                && match command["action"].as_str() {
                    Some("url") => true,
                    Some("navigate") => self
                        .catalog
                        .profiles
                        .get(profile_id)
                        .or_else(|| {
                            self.state
                                .disposable_profiles
                                .get(profile_id)
                                .map(|entry| &entry.profile)
                        })
                        .and_then(|profile| profile.manual_login_url.as_deref())
                        .is_some_and(|url| command["url"] == url),
                    _ => false,
                };
            if !allowed {
                // This is a known preflight refusal, not an attempted physical
                // command. Do not leave unknown activity that fences close.
                return Err("manual_login_automation_unavailable: use native_capture/native_input for visual control, or close and reopen this preserved profile for DOM automation".into());
            }
        }
        self.recover_browser_for_command(&browser_id, command)?;
        self.apply_leave_open_choice(&session_id, command)?;
        let joint_publication = activity.is_some();
        let tab_id = if let Some(edits) = activity {
            self.stage_page_activity(&session_id, now_ms, edits)?
        } else if command.get("taskOperationExpected").is_some()
            && self.activity_can_wait(&session_id, now_ms)
        {
            self.session_manager(&session_id)?
                .tab_for_navigation(&session_id, now_ms)?
                .tab_id
        } else {
            self.tab_for_navigation(&session_id, now_ms)?.tab_id
        };
        let session = self
            .state
            .sessions
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("browser_session_not_found:{session_id}"))?;
        let browser = self
            .state
            .browsers
            .get(&session.browser_id)
            .cloned()
            .ok_or_else(|| "browser_session_browser_missing".to_string())?;
        let tab = self
            .state
            .tabs
            .get(&tab_id)
            .cloned()
            .ok_or_else(|| "browser_session_current_tab_missing".to_string())?;
        // Capture original context once; later polling and navigation do not
        // replace provenance with the inspecting client's descriptive labels.
        if !self.state.tab_metadata.contains_key(&tab.id) {
            let metadata = capture_browser_task_metadata(command, &tab);
            self.state.tab_metadata.insert(tab.id.clone(), metadata);
            self.commit_state()?;
        }
        // Retain the logical target before returning an identity to a client.
        // Provider route issuance and the operator URL are separate joins.
        let handoff = if automatic && command.get("resumeHandoffId").is_none() {
            let record = self.retain_ordinary_task_handoff(&session, &tab, command, now_ms)?;
            if self.state != self.persisted_state {
                self.commit_state()?;
            }
            Some(record)
        } else {
            None
        };
        if return_observation {
            self.effects
                .begin_retained_observation(&self.persisted_state, &browser)?;
        } else {
            self.effects
                .begin_browser_operation(&self.persisted_state, &browser)?;
        }
        let mut response =
            self.effects
                .execute_command(&browser, &tab, &session.id, &session.name, command)?;
        if command["observeChildTabs"] == true {
            let observed = self.effects.execute_command(
                &browser,
                &tab,
                &session.id,
                &session.name,
                &serde_json::json!({"action":"__observe_owned_popup_targets"}),
            )?;
            let children = observed["children"]
                .as_array()
                .ok_or("browser_session_popup_observation_invalid")?
                .iter()
                .map(|child| {
                    Ok((
                        required_string(child, "targetId")?.to_owned(),
                        required_string(child, "openerId")?.to_owned(),
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let (retention, limit, source) =
                self.persistence.session_admission_limits(&session.id)?;
            let (admitted, deferred) = {
                let mut manager = self
                    .manager()?
                    .with_admission_limits(retention, limit, source)?;
                let admitted = manager
                    .observe_child_tabs(&session.id, &children, now_ms)?
                    .len();
                (admitted, manager.deferred_child_tab_count())
            };
            let admission = serde_json::json!({"admittedCount":admitted,"deferredEligibleTargetCount":deferred,
                "limit":limit,"policySource":source,"state":if deferred == 0 {"complete"}else{"deferred"},
                "continuation":"Observe the same task again or increase maximumPopupAdmissions through task_operation capacity; no original input replay"});
            if response["data"].is_object() {
                response["data"]["popupAdmission"] = admission;
            } else {
                response["popupAdmission"] = admission;
            }
            if self.state != self.persisted_state {
                self.commit_state()?;
            }
        }
        if command.get("action").and_then(serde_json::Value::as_str) == Some("navigate")
            && response.get("success").and_then(serde_json::Value::as_bool) == Some(true)
        {
            if let Some(url) = optional_string(command, "url") {
                self.record_navigation(&session.id, url, now_ms)?;
            }
        }
        if response["success"] == true {
            if let Some(ttl) = pending_human_ttl {
                let id = &handoff
                    .as_ref()
                    .ok_or("remote_view_tab_handoff_missing")?
                    .id;
                // An uncertain registration retains its exact key and hold
                // until the owner reconciles it; replay must not discard intent.
                let registration_pending = self
                    .state
                    .pending_human_tabs
                    .get(&tab.id)
                    .is_some_and(|hold| hold.handoff_id == *id)
                    && self.state.remote_view_tab_handoffs[id]
                        .native_observation
                        .as_ref()
                        .is_some_and(|binding| binding.observation.is_none());
                if !registration_pending {
                    self.handle_command_result(&serde_json::json!({
                        "action":"service_remote_view_handoff_resolve", "handoffId":id,
                        "handoffOperation":"prepare_human", "pendingHumanRetentionMs":ttl,
                        "activityAtMs":now_ms,
                    }))?;
                }
                // Registration is continuity context, never evidence of use.
                // Prepare it while the authorized task owner produces the
                // handoff; the public locator remains a read-only projection.
                match self.prepare_native_handoff_observation(id, now_ms) {
                    Ok(_) => {}
                    Err(reason) if reason == "remote_view_native_observation_unsupported" => {}
                    Err(reason) => return Err(reason),
                }
            }
        }
        if let Some(object) = response.as_object_mut() {
            object.insert("browserSession".into(), serde_json::json!({
                "sessionId": session.id, "sessionName": session.name, "profileId": session.profile_id,
                "browserId": browser.id, "tabId": tab.id, "targetId": tab.target_id,
            }));
            if let Some(handoff) = handoff {
                if let Some(identity) = object.get_mut("browserSession") {
                    identity["handoffId"] = serde_json::json!(handoff.id);
                    identity["handoffCreatedAtMs"] = serde_json::json!(handoff.created_at_ms);
                    identity["handoffExpiresAtMs"] = serde_json::json!(handoff.expires_at_ms);
                    identity["handoffUrl"] =
                        serde_json::json!(format!("/remote-view/{}", handoff.id));
                }
            }
        }
        if !joint_publication && !self.effects.pending_browser_activity_ids().is_empty() {
            self.commit_state()?;
        }
        Ok(Some(response))
    }

    /// Retain one request before session admission or CDP tab creation. Completed
    /// responses replay without navigation; unknown outcomes require readback.
    fn execute_managed_tab_new(
        &mut self,
        session_name: &str,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        use sha2::{Digest, Sha256};
        let exact_task_id = self.exact_task_selector(session_name, command)?;
        let response_id = required_string(command, "id")?;
        let id = if command.get("tabRequestId").is_some() {
            required_string(command, "tabRequestId")?
        } else {
            response_id
        };
        if id.len() > 256 {
            return Err("browser_session_tab_request_id_invalid".into());
        }
        let mut identity = command.clone();
        for field in [
            "id",
            "jobId",
            "serviceJobId",
            "connectionInstanceId",
            "requestId",
            "callerId",
            "requestPrincipalSource",
            "dashboardDeploymentGeneration",
        ] {
            identity
                .as_object_mut()
                .ok_or("browser_session_command_invalid")?
                .remove(field);
        }
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&identity).map_err(|_| "browser_session_command_invalid")?
            )
        );
        self.effects.begin_operation(&self.persisted_state)?;
        if let Some(retained) = self.state.managed_tab_requests.get(id) {
            if retained.session_name != session_name || retained.command_digest != digest {
                return Err("browser_session_tab_request_conflict".into());
            }
            let response = retained
                .response
                .clone()
                .ok_or("browser_session_tab_creation_readback_required")?;
            if let Some(handoff) = response
                .pointer("/browserSession/handoffId")
                .and_then(serde_json::Value::as_str)
            {
                self.state
                    .remote_view_tab_handoffs
                    .get(handoff)
                    .ok_or("remote_view_tab_handoff_missing")
                    .map_err(str::to_owned)
                    .and_then(super::browser_session_remote_view::check_handoff_time)?;
                agent_browser_service_model::resolve_remote_view_tab_handoff(&self.state, handoff)
                    .map_err(|_| "browser_session_tab_request_target_closed")?;
            } else {
                // A headless task has no viewer handoff. Its retained native
                // session/tab identity still fences replay after scoped close.
                if self.effects.admits_ordinary_sessions() {
                    return Err("browser_session_tab_request_invalid".into());
                }
                let session_id = response
                    .pointer("/browserSession/sessionId")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("browser_session_tab_request_invalid")?;
                let tab_id = response
                    .pointer("/browserSession/tabId")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("browser_session_tab_request_invalid")?;
                let session = self
                    .state
                    .sessions
                    .get(session_id)
                    .filter(|session| session.name == session_name)
                    .ok_or("browser_session_tab_request_target_closed")?;
                self.state
                    .tabs
                    .get(tab_id)
                    .filter(|tab| {
                        tab.session_id == session.id && tab.browser_id == session.browser_id
                    })
                    .ok_or("browser_session_tab_request_target_closed")?;
            }
            let mut response = response;
            response["id"] = serde_json::json!(response_id);
            return Ok(response);
        }
        let profile = self.ordinary_profile_selector(command)?;
        if self
            .state
            .sessions
            .values()
            .filter(|session| session.name == session_name)
            .any(|session| {
                self.state
                    .browsers
                    .get(&session.browser_id)
                    .is_some_and(|browser| browser.cdp_endpoint.is_empty())
            })
        {
            return Err("manual_login_additional_tabs_unavailable".into());
        }
        if command.get("url").is_some() {
            required_string(command, "url")?;
        }
        if command.get("serviceTabHandle").is_some() {
            return Err("browser_session_tab_handle_join_unavailable".into());
        }
        let matches = self
            .state
            .sessions
            .values()
            .filter(|session| {
                session.name == session_name
                    && exact_task_id.is_none_or(|id| session.id == id)
                    && profile.as_ref().is_none_or(|id| &session.profile_id == id)
            })
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let existing = match matches.as_slice() {
            [] if exact_task_id.is_some() => {
                return Err("browser_session_exact_selector_conflict".into());
            }
            [] => None,
            [id] => Some(id.clone()),
            _ => return Err("browser_session_name_ambiguous".into()),
        };
        if let Some(browser_id) = optional_string(command, "browserId") {
            if existing
                .as_ref()
                .and_then(|id| self.state.sessions.get(id))
                .is_none_or(|session| session.browser_id != browser_id)
            {
                return Err("browser_session_browser_selector_conflict".into());
            }
        }
        if self
            .state
            .managed_tab_requests
            .values()
            .any(|request| request.response.is_none() && request.session_name == session_name)
        {
            return Err("browser_session_tab_creation_readback_required".into());
        }
        self.state.managed_tab_requests.insert(
            id.to_string(),
            agent_browser_service_model::ManagedBrowserTabRequest {
                session_name: session_name.to_string(),
                profile_id: profile.clone().or_else(|| {
                    existing
                        .as_ref()
                        .and_then(|id| self.state.sessions.get(id))
                        .map(|session| session.profile_id.clone())
                }),
                command_digest: digest,
                response: None,
            },
        );
        self.commit_state()?;
        let now_ms = command
            .get("activityAtMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_else(current_unix_ms);
        let session_id = match existing {
            Some(session_id) => {
                self.new_tab(&session_id, now_ms)?;
                session_id
            }
            None => {
                let request = match profile {
                    Some(profile) if self.state.disposable_profiles.contains_key(&profile) => {
                        OpenBrowserSession::existing_disposable(session_name, profile, now_ms)
                    }
                    Some(profile) => {
                        OpenBrowserSession::exact_profile(session_name, profile, now_ms)
                    }
                    None => OpenBrowserSession::disposable(
                        session_name,
                        optional_string(command, "disposablePolicyId")
                            .unwrap_or(DEFAULT_DISPOSABLE_POLICY_ID),
                        now_ms,
                    ),
                };
                self.open(request)?.session_id
            }
        };
        // Execute against the selected tab, never another native tab_new.
        let mut addressed = command.clone();
        addressed["action"] = serde_json::json!(if command.get("url").is_some() {
            "navigate"
        } else {
            "url"
        });
        if optional_string(command, "resumeHandoffId").is_some_and(|id| {
            self.state
                .remote_view_tab_handoffs
                .get(id)
                .is_some_and(|link| link.reopen.is_some())
        }) {
            // Session admission is lazy about its initial tab. Publish that
            // exact target before attesting the one reconstruction command.
            self.tab_for_navigation(&session_id, now_ms)?;
            let task = &self.state.sessions[&session_id];
            let tab = &self.state.tabs[task
                .current_tab_id
                .as_ref()
                .ok_or("browser_session_current_tab_missing")?];
            addressed["sessionId"] = serde_json::json!(task.id);
            addressed["sessionName"] = serde_json::json!(task.name);
            addressed["browserId"] = serde_json::json!(task.browser_id);
            addressed["profileId"] = serde_json::json!(task.profile_id);
            addressed["targetId"] = serde_json::json!(tab.target_id);
            super::browser_host_control::attest_reopen_command(&self.state, &mut addressed)?;
        }
        let mut response = self
            .execute_managed_command(session_name, &addressed)?
            .ok_or("browser_session_managed_route_changed")?;
        if let Some(data) = response
            .get_mut("data")
            .and_then(serde_json::Value::as_object_mut)
        {
            data.insert(
                "tabId".into(),
                response_identity_tab(&self.state, &session_id)?,
            );
        }
        if let Some(handoff_id) = optional_string(command, "resumeHandoffId") {
            if response["success"] == true {
                let mut link = self
                    .state
                    .remote_view_tab_handoffs
                    .get(handoff_id)
                    .ok_or("remote_view_tab_handoff_missing")?
                    .clone();
                if link
                    .recreation
                    .as_ref()
                    .is_none_or(|pending| pending.request_id != id)
                {
                    return Err("remote_view_handoff_recreation_conflict".into());
                }
                super::browser_session_remote_view::check_handoff_time(&link)?;
                link.session_id = response["browserSession"]["sessionId"]
                    .as_str()
                    .ok_or("remote_view_handoff_recreation_identity_missing")?
                    .to_owned();
                link.tab_id = response["browserSession"]["tabId"]
                    .as_str()
                    .ok_or("remote_view_handoff_recreation_identity_missing")?
                    .to_owned();
                let target = agent_browser_service_model::RemoteViewTabHandoffResumeIntent {
                    task_metadata: link
                        .resume
                        .as_ref()
                        .and_then(|intent| intent.task_metadata.clone()),
                    tab_lifetime: link
                        .resume
                        .as_ref()
                        .and_then(|intent| intent.tab_lifetime.clone()),
                    session_name: session_name.to_owned(),
                    profile_id: response["browserSession"]["profileId"]
                        .as_str()
                        .ok_or("remote_view_handoff_recreation_identity_missing")?
                        .to_owned(),
                    disposable_policy_id: link
                        .resume
                        .as_ref()
                        .and_then(|intent| intent.disposable_policy_id.clone()),
                    url: optional_string(command, "url").map(str::to_owned),
                };
                if let Some(lifetime) = &target.tab_lifetime {
                    self.state
                        .tab_lifetimes
                        .insert(link.tab_id.clone(), lifetime.clone());
                }
                if let Some(metadata) = &target.task_metadata {
                    self.state
                        .tab_metadata
                        .insert(link.tab_id.clone(), metadata.clone());
                }
                if let Some(choice) = link.reopen.as_mut() {
                    if choice.request_id != id {
                        return Err("remote_view_handoff_reopen_choice_conflict".into());
                    }
                    choice.reopened_tab_id = Some(link.tab_id.clone());
                    link.native_observation = None;
                }
                link.resume = Some(target);
                link.recreation = None;
                link.target_expired = false;
                link.view = None;
                response["browserSession"]["handoffId"] = serde_json::json!(link.id);
                response["browserSession"]["handoffUrl"] =
                    serde_json::json!(format!("/remote-view/{}", link.id));
                response["browserSession"]["handoffCreatedAtMs"] =
                    serde_json::json!(link.created_at_ms);
                response["browserSession"]["handoffExpiresAtMs"] =
                    serde_json::json!(link.expires_at_ms);
                self.state
                    .remote_view_tab_handoffs
                    .insert(handoff_id.to_owned(), link);
            }
        }
        self.state
            .managed_tab_requests
            .get_mut(id)
            .ok_or("browser_session_tab_request_missing")?
            .response = Some(response.clone());
        self.commit_state()?;
        Ok(response)
    }

    /// An explicit ID is an exact selector, never permission to create a fallback.
    fn exact_task_selector<'a>(
        &self,
        session_name: &str,
        command: &'a serde_json::Value,
    ) -> Result<Option<&'a str>, String> {
        if command.get("sessionId").is_none() {
            return Ok(None);
        }
        let id = required_string(command, "sessionId")?;
        let task = self
            .state
            .sessions
            .get(id)
            .ok_or_else(|| format!("browser_session_not_found:{id}"))?;
        if task.name != session_name {
            return Err("browser_session_exact_selector_conflict".into());
        }
        Ok(Some(id))
    }

    /// Exact catalog selection; a raw profile path must already belong to a
    /// catalog entry. Conflicting explicit selectors fail before admission.
    fn ordinary_profile_selector(
        &self,
        command: &serde_json::Value,
    ) -> Result<Option<String>, String> {
        let mut selected: Option<String> = None;
        for field in ["profileId", "runtimeProfile", "profile"] {
            let Some(raw) = command.get(field) else {
                continue;
            };
            let value = raw
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "browser_session_profile_selector_invalid".to_string())?;
            let matches = self
                .catalog
                .profiles
                .values()
                .chain(
                    self.state
                        .disposable_profiles
                        .values()
                        .map(|allocation| &allocation.profile),
                )
                .filter(|profile| {
                    if field != "profile" || profile.id == value {
                        return profile.id == value;
                    }
                    if profile.name == value || profile.user_data_dir == value {
                        return true;
                    }
                    // Only resolve an alternate spelling for the explicitly named ID.
                    let path = Path::new(value);
                    optional_string(command, "runtimeProfile") == Some(profile.id.as_str())
                        && path.is_absolute()
                        && path.canonicalize().is_ok_and(|canonical| {
                            Self::matches_profile_directory(&profile.user_data_dir, &canonical)
                        })
                })
                .map(|profile| profile.id.clone())
                .collect::<Vec<_>>();
            let id = match matches.as_slice() {
                [id] => id.clone(),
                [] => return Err("browser_session_profile_selector_unknown".into()),
                _ => return Err("browser_session_profile_selector_ambiguous".into()),
            };
            if selected.as_ref().is_some_and(|current| *current != id) {
                return Err("browser_session_profile_selector_conflict".into());
            }
            selected = Some(id);
        }
        Ok(selected)
    }
}

fn capture_task_policy(
    state: &mut BrowserSessionState,
    task_id: &str,
    command: &serde_json::Value,
) -> Result<(), String> {
    if let Some(value) = command.get("taskPolicy") {
        let policy = serde_json::from_value(value.clone()).map_err(|_| "browser_policy_invalid")?;
        let binding = state
            .host_bindings
            .get(task_id)
            .ok_or("browser_policy_hosted_task_required")?;
        state.host_policies.update(
            state.host_policies.revision,
            &binding.request.host_id,
            task_id,
            "set_task",
            Some(policy),
            "configured_app",
            "Explicit task policy",
        )?;
    }
    Ok(())
}

/// Persist reviewed application defaults once; later explicit policy changes win.
fn capture_host_policy_defaults(
    state: &mut BrowserSessionState,
    binding: &agent_browser_service_model::BrowserHostBinding,
    task_id: &str,
) -> Result<(), String> {
    if state
        .host_policies
        .initialized_hosts
        .contains(&binding.host_id)
    {
        return Ok(());
    }
    state
        .host_policies
        .initialized_hosts
        .insert(binding.host_id.clone());
    if let Some(policy) = super::browser_host_context::configured_host(binding)?.policy_defaults {
        state.host_policies.update(
            state.host_policies.revision,
            &binding.host_id,
            task_id,
            "set_app",
            Some(policy),
            "configured_app",
            "Reviewed host policy defaults",
        )?;
    }
    Ok(())
}

fn session_close_disposition_name(
    disposition: agent_browser_service_model::SessionCloseDisposition,
) -> &'static str {
    match disposition {
        agent_browser_service_model::SessionCloseDisposition::BrowserPreserved => {
            "browser_preserved"
        }
        agent_browser_service_model::SessionCloseDisposition::BrowserClosed => "browser_closed",
    }
}

fn required_string<'a>(command: &'a serde_json::Value, field: &str) -> Result<&'a str, String> {
    optional_string(command, field).ok_or_else(|| format!("browser_session_field_missing:{field}"))
}

/// Keep supplied context explicitly descriptive; absent identity is unknown.
fn capture_browser_task_metadata(
    command: &serde_json::Value,
    tab: &agent_browser_service_model::ManagedBrowserTab,
) -> agent_browser_service_model::BrowserTaskMetadata {
    let value = |field| {
        optional_string(command, field)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let mut metadata = agent_browser_service_model::BrowserTaskMetadata {
        created_at_ms: Some(tab.created_at_ms),
        service_name: value("serviceName"),
        agent_name: value("agentName"),
        human_name: value("humanName"),
        origin_kind: value("originKind"),
        task_name: value("taskName"),
        purpose: value("purpose"),
        request_id: value("requestId"),
        job_id: value("serviceJobId").or_else(|| value("jobId")),
        ..Default::default()
    };
    if [
        &metadata.service_name,
        &metadata.agent_name,
        &metadata.human_name,
        &metadata.origin_kind,
        &metadata.task_name,
        &metadata.purpose,
        &metadata.request_id,
        &metadata.job_id,
    ]
    .iter()
    .any(|field| field.is_some())
    {
        metadata.attribution = "supplied".into();
    }
    metadata
}

fn optional_string<'a>(command: &'a serde_json::Value, field: &str) -> Option<&'a str> {
    command
        .get(field)
        .or_else(|| command.get("params").and_then(|params| params.get(field)))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn restoration_uses_published_profile_for_custody_before_selecting_previous_mode() {
        let directory = TempDirectory::new();
        fs::create_dir_all(directory.0.join("work")).unwrap();
        let legacy = directory.0.join("state.json");
        fs::write(&legacy, serde_json::json!({"profiles":{"work":{"id":"work","name":"Synthetic","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
        let launches = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut host = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                launch_attempts: launches.clone(),
                ..FixtureRuntime::default()
            }),
            &legacy,
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 300_000,
                remote_view_desktops: vec![],
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 64 * 1024 * 1024,
            },
        )
        .unwrap();
        let browser: ManagedBrowserInstance = serde_json::from_value(serde_json::json!({"id":"original","profileId":"work","pid":u32::MAX,"cdpEndpoint":"ws://synthetic-original","activeSessionIds":["task"]})).unwrap();
        let session: agent_browser_service_model::ManagedBrowserSession = serde_json::from_value(serde_json::json!({"id":"task","name":"synthetic-mode-owner","profileId":"work","browserId":"original","createdAtMs":1,"lastActivityAtMs":1,"expiresAtMs":u64::MAX,"currentTabId":"tab"})).unwrap();
        let tab: ManagedBrowserTab = serde_json::from_value(serde_json::json!({"id":"tab","targetId":"synthetic-target","browserId":"original","sessionId":"task","createdAtMs":1,"lastActivityAtMs":1})).unwrap();
        host.state
            .browsers
            .insert(browser.id.clone(), browser.clone());
        host.state
            .sessions
            .insert(session.id.clone(), session.clone());
        host.state.tabs.insert(tab.id.clone(), tab.clone());
        host.state
            .profile_operation_ids
            .insert("work".into(), "restore".into());
        host.commit_state().unwrap();
        let profile = host.catalog.profiles["work"].clone();
        assert!(profile.manual_login_url.is_none());
        let original = agent_browser_service_model::RecordedProcessIdentity {
            pid: u32::MAX,
            start_token: "synthetic-exited-original".into(),
            executable_path: Some("/synthetic/must-not-launch".into()),
            browser_family: None,
        };
        let binding = serde_json::json!({"profile":profile,"browser":browser,"session":session,"tab":tab,"original":original,"original_mode":"Cdp","selected_build":null,"previous_build":null,"profile_data_version":null});
        let operation: crate::native::browser_mode_operation::Operation = serde_json::from_value(serde_json::json!({"request":{"operation_id":"restore","browser_id":"original","profile_id":"work","original_process":serde_json::to_string(&original).unwrap(),"executable":"/synthetic/must-not-launch","task_ids":["task"],"requested_mode":"CdpFree"},"phase":"OriginalExited","replacement":null,"close_method":null,"effective_mode":null,"failure":null,"launch_attempts":0,"restoring_previous":true})).unwrap();
        let connection =
            rusqlite::Connection::open(directory.0.join("runtime.mode.sqlite3")).unwrap();
        crate::native::browser_mode_operation::OperationStore::open(
            &directory.0.join("runtime.mode.sqlite3"),
        )
        .unwrap();
        connection.execute_batch("CREATE TABLE browser_mode_owner_bindings(id TEXT PRIMARY KEY,binding TEXT NOT NULL)").unwrap();
        connection
            .execute(
                "INSERT INTO browser_mode_owner_bindings VALUES('restore',?1)",
                [binding.to_string()],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO browser_mode_operations(id,browser_id,terminal,state) VALUES('restore','original',0,?1)",
                [serde_json::to_string(&operation).unwrap()],
            )
            .unwrap();
        let result = host.handle_command_result(&serde_json::json!({"action":"browser_session_mode_convert","sessionId":"task","sessionName":"synthetic-mode-owner","operationId":"restore","mode":"cdp_free","choice":"restore_previous","ownerConfirmed":true})).unwrap();
        assert_eq!(result["effectiveMode"], "cdp", "custody settlement must use the published profile before selecting the retained previous mode: {result}");
        assert_eq!(result["launchAttempts"], 1);
        assert_eq!(
            result["failure"],
            "browser_profile_build_selection_unsupported"
        );
        assert_eq!(
            launches.get(),
            0,
            "the synthetic runtime must not launch a browser"
        );
        assert!(host.catalog.profiles["work"].manual_login_url.is_none());
        assert_ne!(
            result["failure"],
            "mode_operation_launch_custody_readback_required"
        );
    }

    #[test]
    fn retained_mode_native_target_accepts_only_observation_metadata_drift() {
        let directory = TempDirectory::new();
        let legacy = directory.0.join("state.json");
        fs::write(&legacy, serde_json::json!({"profiles":{"work":{"id":"work","name":"Work","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
        let mut host = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                ..FixtureRuntime::default()
            }),
            &legacy,
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 300_000,
                remote_view_desktops: vec![],
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 64 * 1024 * 1024,
            },
        )
        .unwrap();
        let opened = host
            .open(OpenBrowserSession::exact_profile(
                "mode-retained",
                "work",
                1_000,
            ))
            .unwrap();
        host.tab_for_navigation(&opened.session_id, 1_000).unwrap();
        host.state
            .browsers
            .get_mut(&opened.browser_id)
            .unwrap()
            .desktop = Some(agent_browser_service_model::RemoteViewFixedDesktop {
            desktop_id: "fixture-desktop".into(),
            friendly_route_label: "Fixture".into(),
            generation: 1,
        });
        host.commit_state().unwrap();
        let session = host.state.sessions[&opened.session_id].clone();
        let retained = agent_browser_service_model::RemoteViewTabHandoffTarget {
            browser: host.state.browsers[&session.browser_id].clone(),
            tab: host.state.tabs[session.current_tab_id.as_ref().unwrap()].clone(),
            session,
        };
        let session = host.state.sessions.get_mut(&opened.session_id).unwrap();
        session.last_activity_at_ms += 5_000;
        session.expires_at_ms += 5_000;
        host.state
            .tabs
            .get_mut(&retained.tab.id)
            .unwrap()
            .last_activity_at_ms += 5_000;
        host.commit_state().unwrap();
        let target =
            super::browser_mode_host::retained_mode_native_target(&retained, &host.state).unwrap();
        let error = host
            .native_browser_command(&target, &serde_json::json!({"action":"native_close"}))
            .unwrap_err();
        assert_eq!(error, "browser_native_original_identity_unavailable", "unchanged original target must pass the actual Native target guard; fixture has no process custody and cannot dispatch");
        for (pointer, value) in [
            ("/browser/id", serde_json::json!("other")),
            ("/browser/profileId", serde_json::json!("other")),
            ("/browser/pid", serde_json::json!(9001)),
            ("/browser/cdpEndpoint", serde_json::json!("ws://other")),
            ("/browser/desktop/desktop_id", serde_json::json!("other")),
            ("/browser/desktop/generation", serde_json::json!(2)),
            ("/browser/activeSessionIds", serde_json::json!(["peer"])),
            ("/session/id", serde_json::json!("other")),
            ("/session/name", serde_json::json!("other")),
            ("/session/profileId", serde_json::json!("other")),
            ("/session/browserId", serde_json::json!("other")),
            ("/session/createdAtMs", serde_json::json!(9001)),
            ("/session/currentTabId", serde_json::json!("other")),
            ("/tab/id", serde_json::json!("other")),
            ("/tab/targetId", serde_json::json!("other")),
            ("/tab/browserId", serde_json::json!("other")),
            ("/tab/sessionId", serde_json::json!("other")),
            ("/tab/createdAtMs", serde_json::json!(9001)),
        ] {
            let mut changed = serde_json::json!({"browser":&target.browser,"session":&target.session,"tab":&target.tab});
            *changed.pointer_mut(pointer).expect("fixture field exists") = value;
            let changed = agent_browser_service_model::RemoteViewTabHandoffTarget {
                browser: serde_json::from_value(changed["browser"].clone()).unwrap(),
                session: serde_json::from_value(changed["session"].clone()).unwrap(),
                tab: serde_json::from_value(changed["tab"].clone()).unwrap(),
            };
            let mut state = host.state.clone();
            state
                .browsers
                .insert(retained.browser.id.clone(), changed.browser);
            state
                .sessions
                .insert(retained.session.id.clone(), changed.session);
            state.tabs.insert(retained.tab.id.clone(), changed.tab);
            assert!(
                super::browser_mode_host::retained_mode_native_target(&retained, &state).is_err(),
                "identity change must reject: {pointer}"
            );
        }
        let before = host.persisted_state.clone();
        let mut concurrent = before.clone();
        concurrent
            .profile_operation_ids
            .insert("peer-profile".into(), "peer-operation".into());
        host.persistence
            .compare_and_save_session_state(&before, &concurrent)
            .unwrap();
        assert_eq!(
            host.native_browser_command(&target, &serde_json::json!({"action":"native_close"}))
                .unwrap_err(),
            "browser_native_target_changed:refresh task",
            "current target metadata must not bypass concurrent persisted-state fence"
        );
    }

    use agent_browser_service_model::{RemoteViewApplicationAdapter, RemoteViewSessionEffects};
    #[test]
    fn native_handoff_preserves_live_browser_and_pending_mode_operation() {
        for (live, recovery) in [(true, false), (false, false), (false, true)] {
            let directory = TempDirectory::new();
            let legacy = directory.0.join("state.json");
            fs::write(&legacy, serde_json::json!({"profiles":{"work":{"id":"work","name":"Work","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
            let launches = std::rc::Rc::new(std::cell::Cell::new(0));
            let mut host = BrowserSessionHost::load(
                BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy)
                    .unwrap()
                    .0,
                BrowserSessionEffectAdapter::new(FixtureRuntime {
                    live,
                    initial_tabs: true,
                    launch_attempts: launches.clone(),
                    ..FixtureRuntime::default()
                }),
                &legacy,
                BrowserSessionHostConfig {
                    session_idle_timeout_ms: 300_000,
                    remote_view_desktops: Vec::new(),
                    default_disposable_policy: None,
                    exact_url_history_maximum_bytes: 64 * 1024 * 1024,
                },
            )
            .unwrap();
            let opened = host
                .open(OpenBrowserSession::exact_profile(
                    "handoff-pending",
                    "work",
                    1_000,
                ))
                .unwrap();
            host.tab_for_navigation(&opened.session_id, 1_000).unwrap();
            let tab = host.state.sessions[&opened.session_id]
                .current_tab_id
                .clone()
                .unwrap();
            agent_browser_service_model::retain_remote_view_tab_handoff(
                &mut host.state,
                "same-link",
                &opened.session_id,
                &tab,
            )
            .unwrap();
            host.state
                .profile_operation_ids
                .insert("work".into(), "pending-mode".into());
            if recovery {
                host.state.browsers.get_mut(&opened.browser_id).unwrap().pid = u32::MAX;
            }
            host.commit_state().unwrap();
            // Retain the actual nonterminal journal shape that blocks recovery.
            let mode_path = host
                .persistence
                .runtime_database_path()
                .unwrap()
                .with_extension("mode.sqlite3");
            let mut operations =
                super::super::browser_mode_operation::OperationStore::open(&mode_path).unwrap();
            let mut operation = operations
                .request(super::super::browser_mode_operation::Request {
                    operation_id: "pending-mode".into(),
                    browser_id: opened.browser_id.clone(),
                    profile_id: "work".into(),
                    original_process: "original-process-fixture".into(),
                    executable: "/fixture/chrome".into(),
                    executable_sha256: None,
                    task_ids: vec![opened.session_id.clone()],
                    requested_mode: super::super::browser_mode_operation::Mode::CdpFree,
                })
                .unwrap();
            operation.phase = super::super::browser_mode_operation::Phase::Closing;
            if recovery {
                operation.phase = super::super::browser_mode_operation::Phase::ClosePrompt;
                operation.close_method =
                    Some(super::super::browser_mode_operation::CloseMethod::Graceful);
                let original = agent_browser_service_model::RecordedProcessIdentity {
                    pid: u32::MAX,
                    start_token: "linux:missing:1".into(),
                    executable_path: Some("/fixture/chrome".into()),
                    browser_family: Some("chrome".into()),
                };
                operation.request.original_process = serde_json::to_string(&original).unwrap();
                let target = agent_browser_service_model::resolve_remote_view_tab_handoff(
                    &host.state,
                    "same-link",
                )
                .unwrap();
                let frozen = serde_json::json!({"browser":target.browser,"session":target.session,"tab":target.tab});
                let binding = serde_json::json!({"profile":host.catalog.profiles["work"],"browser":target.browser,"session":target.session,"tab":target.tab,"original":original,"original_mode":"Cdp","handoff_targets":{"same-link":frozen}});
                let modes = rusqlite::Connection::open(&mode_path).unwrap();
                modes.execute_batch("CREATE TABLE browser_mode_owner_bindings(id TEXT PRIMARY KEY,binding TEXT NOT NULL)").unwrap();
                modes
                    .execute(
                        "INSERT INTO browser_mode_owner_bindings VALUES('pending-mode',?1)",
                        [binding.to_string()],
                    )
                    .unwrap();
            }
            let journal = serde_json::to_string(&operation).unwrap();
            rusqlite::Connection::open(&mode_path)
                .unwrap()
                .execute(
                    "UPDATE browser_mode_operations SET state=?1 WHERE id='pending-mode'",
                    [&journal],
                )
                .unwrap();
            let before = launches.get();
            let result = host.handle_command_result(&serde_json::json!({
                "action":"service_remote_view_handoff_resolve", "handoffId":"same-link",
                "nativeDesktop":true, "activityAtMs":2_000,
            }));
            if recovery {
                let response = result.expect("missing frozen original exposes read-only controls");
                assert_eq!(response["status"], "mode_recovery");
                assert_eq!(response["operatorVisible"]["state"], "not_ready");
                assert_eq!(response["modeRecovery"]["operationId"], "pending-mode");
            } else if live {
                let response =
                    result.expect("a pending mode change must not block the original live desktop");
                assert_eq!(response["operatorVisible"]["state"], "ready");
                assert_eq!(response["browserId"], opened.browser_id);
                assert_eq!(response["tabId"], tab);
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .contains("browser_profile_operation_in_progress"),
                    "a missing original must retain the original mode fence"
                );
            }
            assert_eq!(
                launches.get(),
                before,
                "handoff must not launch a replacement"
            );
            assert_eq!(host.state.profile_operation_ids["work"], "pending-mode");
            assert_eq!(operations.read("pending-mode").unwrap(), Some(operation));
            assert_eq!(host.state.remote_view_tab_handoffs["same-link"].tab_id, tab);
        }
    }

    #[test]
    fn host_control_return_observation_during_mode_conversion_preserves_pending_operation() {
        retained_return_observation_fixture(|host| (host, None));
    }

    #[test]
    fn configured_remote_host_control_return_preserves_pending_operation() {
        retained_return_observation_fixture(|host| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let adapter = RemoteViewApplicationAdapter::new(
                "agent-browser".into(),
                super::super::remote_view_application_http::RemoteViewApplicationHttp::new(
                    &format!("http://{}", listener.local_addr().unwrap()),
                    std::time::Duration::from_secs(1),
                )
                .unwrap(),
            )
            .unwrap();
            let store = BrowserSessionSqliteStore::launch_custody_fixture(
                rusqlite::Connection::open_in_memory().unwrap(),
                true,
            )
            .unwrap();
            let effects =
                RemoteViewSessionEffects::new(host.effects, adapter, store, vec![], || {
                    uuid::Uuid::new_v4().to_string()
                })
                .unwrap();
            (
                BrowserSessionHost {
                    persistence: host.persistence,
                    effects,
                    catalog: host.catalog,
                    state: host.state,
                    persisted_state: host.persisted_state,
                    manager_config: host.manager_config,
                    exact_url_history_maximum_bytes: host.exact_url_history_maximum_bytes,
                    native_use_cursor: host.native_use_cursor,
                    selection_projection: host.selection_projection,
                    refreshed_revision: None,
                    change_cursor: None,
                },
                Some(listener),
            )
        });
    }

    fn retained_return_observation_fixture<
        E: BrowserSessionEffects + ManagedBrowserCommandEffects,
    >(
        wrap: impl Fn(
            BrowserSessionHost<BrowserSessionJsonStore, BrowserSessionEffectAdapter<FixtureRuntime>>,
        ) -> (
            BrowserSessionHost<BrowserSessionJsonStore, E>,
            Option<std::net::TcpListener>,
        ),
    ) {
        for live in [true, false] {
            use crate::test_utils::EnvGuard;
            let directory = TempDirectory::new();
            let guard = EnvGuard::new(&[
                "HOME",
                "AGENT_BROWSER_HOME",
                "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
            ]);
            guard.set("HOME", directory.0.to_str().unwrap());
            guard.set(
                "AGENT_BROWSER_HOME",
                directory.0.join(".agent-browser").to_str().unwrap(),
            );
            guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
            fs::create_dir_all(directory.0.join(".agent-browser/service")).unwrap();
            let legacy = directory.0.join("state.json");
            fs::write(&legacy, serde_json::json!({"profiles":{"work":{"id":"work","name":"Work","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
            let launches = std::rc::Rc::new(std::cell::Cell::new(0));
            let mut host = BrowserSessionHost::load(
                BrowserSessionJsonStore::new(&directory.0),
                BrowserSessionEffectAdapter::new(FixtureRuntime {
                    live,
                    initial_tabs: true,
                    launch_attempts: launches.clone(),
                    ..FixtureRuntime::default()
                }),
                &legacy,
                BrowserSessionHostConfig {
                    session_idle_timeout_ms: 300_000,
                    remote_view_desktops: Vec::new(),
                    default_disposable_policy: None,
                    exact_url_history_maximum_bytes: 64 * 1024 * 1024,
                },
            )
            .unwrap();
            let opened = host
                .open(OpenBrowserSession::exact_profile(
                    "return-pending",
                    "work",
                    1_000,
                ))
                .unwrap();
            host.tab_for_navigation(&opened.session_id, 1_000).unwrap();
            let browser = host.state.sessions[&opened.session_id].browser_id.clone();
            let tab = host.state.tabs[host.state.sessions[&opened.session_id]
                .current_tab_id
                .as_ref()
                .unwrap()]
            .clone();
            // Hosted proof exercises the same signed observation admission. Public
            // standalone tests additionally verify the actual managed OS process.
            host.state.host_bindings.insert(opened.session_id.clone(), serde_json::from_value(serde_json::json!({"request":{"version":1,"hostId":"app","participantId":"participant","sessionId":"app-session","placement":{"mode":"required","desktop":{"desktopId":"desktop","generation":1}}},"desktop":{"desktop_id":"desktop","friendly_route_label":"Desktop 1","generation":1}})).unwrap());
            host.state
                .profile_operation_ids
                .insert("work".into(), "pending-mode".into());
            host.commit_state().unwrap();
            super::super::browser_host_control::change(
                &browser, "takeover", 0, "operator", "Assist", true,
            )
            .unwrap();
            let proof = super::super::browser_host_control::attest_return_observation(serde_json::json!({"browserId":browser,"taskId":opened.session_id,"profileId":"work","targetId":tab.target_id,"expectedEpoch":1,"actor":"operator","reason":"Return after assistance"})).unwrap();
            let command = serde_json::json!({"action":"url","sessionName":"return-pending","sessionId":opened.session_id,"targetId":tab.target_id,"hostControlFreshObservation":true,"retainedTaskOnly":true,"hostControlReturnObservation":proof});
            let before = launches.get();
            let (mut host, provider) = wrap(host);
            let result = host.execute_managed_command("return-pending", &command);
            if live {
                let response = result.unwrap().unwrap();
                assert_eq!(response["data"]["action"], "url");
                assert_eq!(response["data"]["targetId"], tab.target_id);
            } else {
                assert_eq!(
                    result.unwrap_err(),
                    "browser_control_fresh_observation_cannot_recover_browser"
                );
            }
            if let Some(provider) = provider {
                assert!(
                    matches!(provider.accept(),Err(error) if error.kind()==std::io::ErrorKind::WouldBlock)
                );
            }
            assert_eq!(launches.get(), before);
            assert_eq!(host.state().profile_operation_ids["work"], "pending-mode");
            assert_eq!(
                super::super::browser_host_control::metadata(&browser).unwrap()["owner"],
                "human"
            );
            let mut ordinary = command;
            ordinary
                .as_object_mut()
                .unwrap()
                .remove("hostControlReturnObservation");
            assert!(host
                .execute_managed_command("return-pending", &ordinary)
                .unwrap_err()
                .contains("browser_profile_operation_pending"));
        }
    }

    #[test]
    fn host_control_return_observation_cannot_recover_while_human_is_still_held() {
        use crate::test_utils::EnvGuard;
        let directory = TempDirectory::new();
        let guard = EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        ]);
        guard.set("HOME", directory.0.to_str().unwrap());
        guard.set(
            "AGENT_BROWSER_HOME",
            directory.0.join(".agent-browser").to_str().unwrap(),
        );
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        fs::create_dir_all(directory.0.join(".agent-browser/service")).unwrap();
        let legacy = directory.0.join("state.json");
        fs::write(&legacy, serde_json::json!({"profiles":{"work":{"id":"work","name":"Work","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
        let launches = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut host = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                launch_attempts: launches.clone(),
                ..FixtureRuntime::default()
            }),
            &legacy,
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 300_000,
                remote_view_desktops: Vec::new(),
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 64 * 1024 * 1024,
            },
        )
        .unwrap();
        let opened = host
            .open(OpenBrowserSession::exact_profile(
                "return-held",
                "work",
                1_000,
            ))
            .unwrap();
        let browser = host.state.sessions[&opened.session_id].browser_id.clone();
        super::super::browser_host_control::change(
            &browser, "takeover", 0, "operator", "Assist", true,
        )
        .unwrap();
        assert!(
            !super::super::browser_host_control::read(&browser)
                .unwrap()
                .awaiting_observation
        );
        let before = host.state.clone();
        let launched_before = launches.get();
        let error = host
            .recover_browser_for_command(
                &browser,
                &serde_json::json!({"action":"url","hostControlFreshObservation":true}),
            )
            .unwrap_err();
        assert_eq!(
            error,
            "browser_control_fresh_observation_cannot_recover_browser"
        );
        assert_eq!(
            launches.get(),
            launched_before,
            "no replacement launch before observation"
        );
        assert_eq!(
            host.state, before,
            "retained task and browser identity stay intact"
        );
        let control = super::super::browser_host_control::read(&browser).unwrap();
        assert!(control.human);
        assert_eq!(control.epoch, 1);
    }

    use super::*;
    use crate::native::browser_session_runtime::{
        BrowserRuntimeDriver, BrowserSessionEffectAdapter,
    };
    use agent_browser_service_model::{
        BrowserLaunch, BrowserProfileCatalogEntry, BrowserTabAcquisition, ManagedBrowserInstance,
        ManagedBrowserTab,
    };
    use std::fs;
    use std::path::PathBuf;

    #[derive(Default)]
    struct FixtureRuntime {
        launches: usize,
        launch_attempts: std::rc::Rc<std::cell::Cell<u32>>,
        live: bool,
        attachment_required: bool,
        attached: bool,
        next_tab: usize,
        pending_intent: Option<BrowserLaunchIntent>,
        initial_tabs: bool,
        navigation_failure: bool,
        browser_close_failure: bool,
        navigation_attempts: std::rc::Rc<std::cell::Cell<u32>>,
        acknowledgements: std::rc::Rc<std::cell::Cell<u32>>,
    }

    impl agent_browser_service_model::RemoteViewBrowserProcessEffects for FixtureRuntime {
        fn launch(
            &mut self,
            _profile: &BrowserProfileCatalogEntry,
            _intent: &BrowserLaunchIntent,
            _environment: agent_browser_service_model::RemoteViewPrivateLaunchEnvironment,
            _observation: &agent_browser_service_model::RemoteViewAssignmentObservation,
        ) -> Result<BrowserLaunch, agent_browser_service_model::RemoteViewBrowserProcessError>
        {
            panic!("retained observation must not launch a Remote View process")
        }
    }

    impl BrowserRuntimeDriver for FixtureRuntime {
        fn begin_retained_observation(
            &mut self,
            expected: &BrowserSessionState,
            browser: &ManagedBrowserInstance,
        ) -> Result<(), String> {
            if expected.browsers.get(&browser.id) != Some(browser) {
                return Err("fixture_observation_changed".into());
            }
            Ok(())
        }
        fn pending_launch_intent(&self) -> Option<BrowserLaunchIntent> {
            self.pending_intent.clone()
        }
        fn acknowledge_launch_publication(&mut self) {
            if self.pending_intent.take().is_some() {
                self.acknowledgements.set(self.acknowledgements.get() + 1);
            }
        }
        fn browser_is_live(&mut self, _browser: &ManagedBrowserInstance) -> Result<bool, String> {
            self.attached = self.live;
            Ok(self.live)
        }

        fn launch_browser(
            &mut self,
            profile: &BrowserProfileCatalogEntry,
            desktop: Option<&agent_browser_service_model::RemoteViewFixedDesktop>,
        ) -> Result<BrowserLaunch, String> {
            self.launches += 1;
            self.launch_attempts.set(self.launch_attempts.get() + 1);
            Ok(BrowserLaunch {
                process_identity: None,
                browser_id: format!("browser:{}:{}", profile.id, self.launches),
                pid: 4242,
                cdp_endpoint: "ws://127.0.0.1:9422/devtools/browser/test".to_string(),
                desktop: desktop.cloned(),
            })
        }

        fn close_browser(&mut self, _browser: &ManagedBrowserInstance) -> Result<(), String> {
            if self.browser_close_failure {
                return Err("synthetic_browser_cleanup_failed".into());
            }
            Ok(())
        }

        fn acquire_initial_tab(
            &mut self,
            browser: &ManagedBrowserInstance,
            _attributed_target_ids: &[String],
        ) -> Result<BrowserTabAcquisition, String> {
            if self.initial_tabs {
                let mut tab = self.create_tab(browser)?;
                tab.source = agent_browser_service_model::BrowserTabSource::SessionInitial;
                return Ok(tab);
            }
            Err("unused".to_string())
        }

        fn create_tab(
            &mut self,
            _browser: &ManagedBrowserInstance,
        ) -> Result<BrowserTabAcquisition, String> {
            self.next_tab += 1;
            Ok(BrowserTabAcquisition {
                tab_id: format!("tab-{}", self.next_tab),
                target_id: format!("target-{}", self.next_tab),
                source: agent_browser_service_model::BrowserTabSource::ExplicitNew,
            })
        }

        fn close_tab(
            &mut self,
            _browser: &ManagedBrowserInstance,
            _tab: &ManagedBrowserTab,
        ) -> Result<(), String> {
            Ok(())
        }

        fn navigate(
            &mut self,
            _browser: &ManagedBrowserInstance,
            _tab: &ManagedBrowserTab,
            _url: &str,
        ) -> Result<(), String> {
            self.navigation_attempts
                .set(self.navigation_attempts.get() + 1);
            if self.navigation_failure {
                return Err("synthetic_navigation_outcome_unknown".into());
            }
            Ok(())
        }

        fn focus_browser(
            &mut self,
            _browser: &ManagedBrowserInstance,
            _tab: Option<&ManagedBrowserTab>,
        ) -> Result<(), String> {
            Ok(())
        }

        fn execute_command(
            &mut self,
            browser: &ManagedBrowserInstance,
            tab: &ManagedBrowserTab,
            session_id: &str,
            session_name: &str,
            command: &serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            if self.attachment_required && !self.attached {
                return Err("browser_session_runtime_browser_missing".into());
            }
            Ok(serde_json::json!({
                "id": command.get("id").cloned().unwrap_or_default(),
                "success": true,
                "data": {
                    "browserId": browser.id,
                    "tabId": tab.id,
                    "targetId": tab.target_id,
                    "sessionId": session_id,
                    "sessionName": session_name,
                    "action": command.get("action").cloned().unwrap_or_default(),
                }
            }))
        }
    }

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "agent-browser-session-host-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn pending_mode_replacement_window_observation_ignores_peer_activity() {
        use std::io::{Read, Write};
        use std::time::{Duration, Instant};
        let environment = crate::test_utils::EnvGuard::new(&[
            "AGENT_BROWSER_REMOTE_VIEW_ORIGIN",
            "AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE",
        ]);
        environment.remove("AGENT_BROWSER_REMOTE_VIEW_CONTROL_TOKEN_FILE");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        environment.set(
            "AGENT_BROWSER_REMOTE_VIEW_ORIGIN",
            &format!("http://{}", listener.local_addr().unwrap()),
        );
        listener.set_nonblocking(true).unwrap();
        let original =
            crate::process_identity::capture_process_identity(std::process::id(), None, None)
                .unwrap();
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        let target: agent_browser_service_model::RemoteViewApplicationTarget =
            serde_json::from_value(fixture["assignmentObservation"]["target"].clone()).unwrap();
        let token = original.start_token.strip_prefix("linux:").unwrap();
        let (boot, start) = token.split_once(':').unwrap();
        let snapshot = serde_json::json!({
            "desktopId":target.viewing_desktop_id,"generation":target.viewing_generation,
            "windows":{"windows":[{"id":1,"pid":original.pid,"active":true,
                "x":0,"y":0,"width":100,"height":100,
                "processIdentity":{"pid":original.pid,"executable":original.executable_path,
                    "boot_id":boot,"start_token":start}}]}
        })
        .to_string();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut bytes = Vec::new();
                        loop {
                            let mut chunk = [0; 4096];
                            let count = stream.read(&mut chunk).unwrap();
                            assert!(count > 0, "observation request ended early");
                            bytes.extend_from_slice(&chunk[..count]);
                            assert!(bytes.len() < 32_768);
                            if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                                let headers = String::from_utf8_lossy(&bytes[..end]);
                                let length: usize = headers
                                    .lines()
                                    .find_map(|line| {
                                        let (name, value) = line.split_once(':')?;
                                        name.eq_ignore_ascii_case("content-length")
                                            .then(|| value.trim().parse().unwrap())
                                    })
                                    .unwrap();
                                if bytes.len() >= end + 4 + length {
                                    break;
                                }
                            }
                        }
                        assert!(String::from_utf8_lossy(&bytes)
                            .starts_with("POST /v1/agent-desktop/observe HTTP/1.1"));
                        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",snapshot.len(),snapshot).unwrap();
                        return true;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("observation listener failed: {error}"),
                }
            }
            false
        });
        let directory = TempDirectory::new();
        let store = BrowserSessionSqliteStore::launch_custody_fixture(
            rusqlite::Connection::open(directory.0.join("runtime.sqlite3")).unwrap(),
            true,
        )
        .unwrap();
        store
            .save_profile_catalog(&BrowserProfileCatalog::default())
            .unwrap();
        let mut host = BrowserSessionHost::load(
            store,
            BrowserSessionEffectAdapter::new(FixtureRuntime::default()),
            &directory.0.join("unused.json"),
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 300_000,
                remote_view_desktops: Vec::new(),
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 1024,
            },
        )
        .unwrap();
        let before = host.persisted_state.clone();
        let mut current = before.clone();
        current.next_session_sequence += 1;
        host.persistence
            .compare_and_save_session_state(&before, &current)
            .unwrap();
        let ready = host.native_process_window_ready(&original, &target);
        let observed = server.join().unwrap();
        assert!(
            ready.is_ok(),
            "peer activity must not block observation: {ready:?}"
        );
        assert!(observed, "readiness must observe the exact process window");
        assert_eq!(host.persistence.load_session_state().unwrap(), current);
    }

    #[test]
    fn host_publishes_observed_launch_and_aggregate_atomically_before_acknowledgement() {
        use agent_browser_service_model::{LaunchCustodyAdmission, RemoteViewFixedDesktop};
        let directory = TempDirectory::new();
        let database = directory.0.join("runtime.sqlite3");
        let open_store = |initialize| {
            BrowserSessionSqliteStore::launch_custody_fixture(
                rusqlite::Connection::open(&database).unwrap(),
                initialize,
            )
            .unwrap()
        };
        let mut store = open_store(true);
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../docs/dev/contracts/remote-view-application-r3.v1.fixture.json"
        ))
        .unwrap();
        let intent = BrowserLaunchIntent {
            intent_id: uuid::Uuid::new_v4().to_string(),
            profile_id: "profile-a".into(),
            assignment: serde_json::from_value(fixture["assignment"].clone()).unwrap(),
        };
        let initial = store.load_session_state().unwrap();
        let mut unsupported = BrowserSessionJsonStore::new(&directory.0.join("unsupported"));
        assert_eq!(
            unsupported
                .publish_session_state(&initial, &initial, Some(&intent))
                .unwrap_err(),
            "browser_session_launch_publication_unsupported"
        );
        store.admit_launch_intent(&intent, &initial).unwrap();
        let launch = BrowserLaunch {
            process_identity: None,
            browser_id: "host-browser".into(),
            pid: 42,
            cdp_endpoint: "http://127.0.0.1:9222".into(),
            desktop: Some(RemoteViewFixedDesktop {
                desktop_id: intent.assignment.desktop_id.clone(),
                generation: intent.assignment.generation,
                friendly_route_label: String::new(),
            }),
        };
        store.observe_launch_intent(&intent, &launch).unwrap();
        let acknowledgements = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut host = BrowserSessionHost {
            persistence: store,
            effects: BrowserSessionEffectAdapter::new(FixtureRuntime {
                pending_intent: Some(intent.clone()),
                acknowledgements: acknowledgements.clone(),
                ..FixtureRuntime::default()
            }),
            catalog: BrowserProfileCatalog::default(),
            state: initial.clone(),
            persisted_state: initial.clone(),
            manager_config: BrowserSessionManagerConfig::default(),
            exact_url_history_maximum_bytes: 1024,
            native_use_cursor: 0,
            selection_projection: false,
            refreshed_revision: None,
            change_cursor: None,
        };
        host.state.browsers.insert(
            launch.browser_id.clone(),
            ManagedBrowserInstance {
                id: launch.browser_id.clone(),
                profile_id: intent.profile_id.clone(),
                pid: launch.pid + 1,
                cdp_endpoint: launch.cdp_endpoint,
                desktop: launch.desktop,
                active_session_ids: vec![],
            },
        );
        assert_eq!(
            host.commit_state().unwrap_err(),
            "browser_session_launch_publication_conflict"
        );
        assert_eq!(acknowledgements.get(), 0);
        assert_eq!(host.persisted_state, initial);
        assert!(host.effects.pending_launch_intent().is_some());
        let mut peer = open_store(false);
        assert_eq!(peer.load_session_state().unwrap(), initial);
        host.state.browsers.get_mut(&launch.browser_id).unwrap().pid = launch.pid;
        // Ordinary observations do not publish or consume process-effect custody.
        peer.compare_and_save_session_state(&initial, &host.state)
            .unwrap();
        assert_eq!(peer.load_session_state().unwrap(), host.state);
        assert!(!peer.unpublished_launch_records().unwrap()[0].published);
        peer.compare_and_save_session_state(&host.state, &initial)
            .unwrap();
        let mut competing = initial.clone();
        competing.next_session_sequence += 1;
        peer.compare_and_save_session_state(&initial, &competing)
            .unwrap();
        host.commit_state().unwrap();
        assert_eq!(
            host.state.next_session_sequence,
            competing.next_session_sequence
        );
        assert_eq!(peer.load_session_state().unwrap(), host.state);
        assert_eq!(acknowledgements.get(), 1);
        assert!(host.effects.pending_launch_intent().is_none());
        assert_eq!(host.persisted_state, host.state);
        assert_eq!(peer.load_session_state().unwrap(), host.state);
        match peer.admit_launch_intent(&intent, &host.state).unwrap() {
            LaunchCustodyAdmission::Existing(record) => assert!(record.published),
            LaunchCustodyAdmission::New => panic!("publication must retain the original intent"),
        }
    }

    #[test]
    fn hosted_context_publishes_with_task_or_not_at_all() {
        let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_HOSTS_FILE"]);
        let directory = TempDirectory::new();
        let registry = directory.0.join("hosts.json");
        fs::write(
            &registry,
            serde_json::json!({"version":1,"hosts":{"app":{
                "origin":"https://app.example.test","providerApplication":"agent-browser",
                "policyDefaults":{"version":1,"deniedActions":["evaluate"],"artifactDestinations":{}}
            }}})
            .to_string(),
        )
        .unwrap();
        guard.set("AGENT_BROWSER_HOSTS_FILE", registry.to_str().unwrap());
        let task_policy =
            serde_json::json!({"version":1,"deniedActions":["click"],"artifactDestinations":{}});
        struct Store {
            state: BrowserSessionState,
            catalog: BrowserProfileCatalog,
            fail: bool,
            attempts: Vec<BrowserSessionState>,
        }
        impl BrowserSessionPersistence for Store {
            fn load_session_state(&self) -> Result<BrowserSessionState, String> {
                Ok(self.state.clone())
            }
            fn compare_and_save_session_state(
                &mut self,
                expected: &BrowserSessionState,
                next: &BrowserSessionState,
            ) -> Result<(), String> {
                assert_eq!(expected, &self.state);
                // Every publication candidate must carry context with the new task.
                for session in next.sessions.values() {
                    assert!(
                        next.host_bindings.contains_key(&session.id),
                        "task publication omitted hosted context"
                    );
                    assert!(
                        next.host_policies.app_defaults["app"]
                            .denied_actions
                            .contains("evaluate"),
                        "task publication omitted configured app defaults"
                    );
                    assert!(
                        next.host_policies.task_overrides[&session.id]
                            .denied_actions
                            .contains("click"),
                        "task publication omitted explicit task policy"
                    );
                    let effective = next.host_policies.effective("app", &session.id).unwrap();
                    assert!(effective.denied_actions.contains("click"));
                    assert!(
                        !effective.denied_actions.contains("evaluate"),
                        "task policy must replace the default"
                    );
                }
                self.attempts.push(next.clone());
                if self.fail {
                    return Err("synthetic_publication_failure".into());
                }
                self.state = next.clone();
                Ok(())
            }
            fn load_or_import_profile_catalog(
                &self,
                _: &Path,
            ) -> Result<BrowserProfileCatalogLoad, String> {
                Ok(BrowserProfileCatalogLoad {
                    catalog: self.catalog.clone(),
                    diagnostics: vec![],
                    imported_legacy_profiles: false,
                })
            }
            fn save_profile_catalog(&self, _: &BrowserProfileCatalog) -> Result<(), String> {
                panic!("unexpected profile mutation")
            }
        }
        use agent_browser_service_model::{
            BrowserDesktopBinding, BrowserHostBinding, BrowserPlacement, BrowserProfileKind,
            RemoteViewFixedDesktop,
        };
        for fail in [false, true] {
            let desktop = RemoteViewFixedDesktop {
                desktop_id: "app-desktop".into(),
                generation: 1,
                friendly_route_label: "app".into(),
            };
            let profile = BrowserProfileCatalogEntry {
                manual_login_url: None,
                id: "work".into(),
                name: "work".into(),
                user_data_dir: "/synthetic/work".into(),
                kind: BrowserProfileKind::Named,
            };
            let catalog = BrowserProfileCatalog {
                profiles: std::collections::BTreeMap::from([(profile.id.clone(), profile)]),
                ..BrowserProfileCatalog::default()
            };
            let mut state = BrowserSessionState::default();
            state.browsers.insert(
                "browser".into(),
                ManagedBrowserInstance {
                    id: "browser".into(),
                    profile_id: "work".into(),
                    pid: 42,
                    cdp_endpoint: "http://synthetic".into(),
                    desktop: Some(desktop.clone()),
                    active_session_ids: vec![],
                },
            );
            let mut host = BrowserSessionHost {
                persistence: Store {
                    state: state.clone(),
                    catalog: catalog.clone(),
                    fail,
                    attempts: vec![],
                },
                effects: BrowserSessionEffectAdapter::new(FixtureRuntime {
                    live: true,
                    ..Default::default()
                }),
                catalog,
                state: state.clone(),
                persisted_state: state.clone(),
                manager_config: BrowserSessionManagerConfig {
                    session_idle_timeout_ms: 1000,
                    remote_view_desktops: vec![
                        agent_browser_service_model::RemoteViewDesktopCandidate {
                            desktop,
                            ready: true,
                        },
                    ],
                },
                exact_url_history_maximum_bytes: 1024,
                native_use_cursor: 0,
                selection_projection: false,
                refreshed_revision: None,
                change_cursor: None,
            };
            let binding = BrowserHostBinding {
                version: 1,
                host_id: "app".into(),
                participant_id: "participant".into(),
                session_id: "app-session".into(),
                placement: BrowserPlacement::Required {
                    desktop: BrowserDesktopBinding {
                        desktop_id: "app-desktop".into(),
                        generation: 1,
                    },
                },
            };
            let result = host.open_with_host_binding_policy(
                OpenBrowserSession::exact_profile("task", "work", 1)
                    .with_placement(binding.placement.clone()),
                Some(binding.clone()),
                Some(&task_policy),
            );
            assert_eq!(host.persistence.attempts.len(), 1);
            if fail {
                assert_eq!(result.unwrap_err(), "synthetic_publication_failure");
                assert_eq!(host.persistence.state, state);
            } else {
                let opened = result.unwrap();
                assert_eq!(
                    host.persistence.state.host_bindings[&opened.session_id].request,
                    binding
                );
                assert!(host
                    .persistence
                    .state
                    .sessions
                    .contains_key(&opened.session_id));
                assert!(host
                    .persistence
                    .state
                    .host_policies
                    .initialized_hosts
                    .contains("app"));
                assert!(
                    host.persistence.state.host_policies.task_overrides[&opened.session_id]
                        .denied_actions
                        .contains("click")
                );
            }
        }
    }

    #[test]
    fn startup_reaper_preserves_empty_and_failed_loads_without_a_host() {
        type FixtureHost = BrowserSessionHost<
            BrowserSessionJsonStore,
            BrowserSessionEffectAdapter<FixtureRuntime>,
        >;
        let mut host: Option<FixtureHost> = None;
        reap_browser_session_host(&mut host, || Ok(None)).unwrap();
        assert!(host.is_none());
        assert_eq!(
            reap_browser_session_host(&mut host, || Err("retained state unavailable".into()))
                .unwrap_err(),
            "retained state unavailable"
        );
        assert!(host.is_none());
    }

    #[test]
    fn exact_tab_history_and_handoff_survive_later_browser_cleanup_failure() {
        use crate::connection::stable_time::{fixture_stamp, Fixture};
        let _time = Fixture::observe_with(|| Ok(fixture_stamp(10_000)));
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles":{"work":{"id":"work","name":"Work",
                "userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}})
            .to_string(),
        )
        .unwrap();
        let mut host = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy_path)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                browser_close_failure: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 1_000,
                remote_view_desktops: vec![],
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 1024,
            },
        )
        .unwrap();
        let original = host
            .open(OpenBrowserSession::exact_profile("task", "work", 100))
            .unwrap();
        let tab = host.tab_for_navigation(&original.session_id, 100).unwrap();
        host.state.tab_lifetimes.insert(
            tab.tab_id.clone(),
            agent_browser_service_model::BrowserTabLifetime {
                inactivity_ms: Some(30),
                pressure_inactivity_ms: None,
            },
        );
        let session = host.state.sessions[&original.session_id].clone();
        let original_tab = host.state.tabs[&tab.tab_id].clone();
        let destination = "https://example.test/saved";
        let handoff = host
            .retain_ordinary_task_handoff(
                &session,
                &original_tab,
                &serde_json::json!({"url": destination}),
                100,
            )
            .unwrap();
        host.retain_handoff_destination(&tab.tab_id, destination);
        host.commit_state().unwrap();

        assert_eq!(
            host.reap(130).unwrap_err(),
            "synthetic_browser_cleanup_failed"
        );
        assert!(!host.state.tabs.contains_key(&tab.tab_id));
        assert!(host.state.remote_view_tab_handoffs[&handoff.id].target_expired);
        let history = host.state.tab_history.last().unwrap();
        assert_eq!(history.id, tab.tab_id);
        assert_eq!(
            history.reason,
            agent_browser_service_model::BrowserTabEndReason::InactivityExpired
        );

        host.recreate_expired_handoff(&handoff.id, 131, None, false)
            .unwrap();
        let restored =
            agent_browser_service_model::resolve_remote_view_tab_handoff(&host.state, &handoff.id)
                .unwrap();
        assert_ne!(restored.tab.id, tab.tab_id);
        assert_eq!(restored.session.profile_id, "work");
        assert_eq!(restored.browser.id, original.browser_id);
        assert!(host
            .state
            .navigation_history
            .iter()
            .any(|row| { row.tab_id == restored.tab.id && row.url == destination }));
    }

    #[cfg(unix)]
    #[test]
    fn maintenance_startup_reuses_a_complete_foreground_snapshot() {
        let directory = TempDirectory::new();
        let env = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        ]);
        env.set("HOME", directory.0.to_str().unwrap());
        env.set(
            "AGENT_BROWSER_HOME",
            directory.0.join(".agent-browser").to_str().unwrap(),
        );
        env.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        let store = BrowserSessionSqliteStore::default_sqlite().unwrap();
        let mut state = store.load_session_state().unwrap();
        state.browsers.insert(
            "fixture".into(),
            agent_browser_service_model::ManagedBrowserInstance {
                id: "fixture".into(),
                profile_id: "fixture".into(),
                pid: 42,
                cdp_endpoint: String::new(),
                desktop: None,
                active_session_ids: vec![],
            },
        );
        store.save_session_state(&state).unwrap();
        let shared = BrowserSessionHosts::default();
        let owner = load_default_browser_session_host().unwrap();
        *shared.requests.lock().unwrap() = Some(owner);
        state.browsers.get_mut("fixture").unwrap().pid = 43;
        store.save_session_state(&state).unwrap();
        let before = super::super::browser_session_store::session_snapshot_read_count();
        let mut maintenance = load_maintenance_host(&shared).unwrap().unwrap();
        maintenance.refresh_before_ordinary_command().unwrap();
        assert_eq!(maintenance.state(), &state);
        assert_eq!(
            super::super::browser_session_store::session_snapshot_read_count() - before,
            0,
            "maintenance reread retained history"
        );
        drop(maintenance);
        // The first cleanup timer can fire during foreground input.
        std::thread::scope(|scope| {
            let (ready, wait) = std::sync::mpsc::channel();
            let requests = &shared.requests;
            scope.spawn(move || {
                let _input = requests.lock().unwrap();
                ready.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(500));
            });
            wait.recv().unwrap();
            let busy = load_maintenance_host(&shared).unwrap().unwrap();
            assert_eq!(busy.state(), &state);
            assert_eq!(
                super::super::browser_session_store::session_snapshot_read_count() - before,
                0,
                "overlapping input caused a full reload"
            );
        });
        // A partial view must never supply a full snapshot.
        shared
            .requests
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .selection_projection = true;
        let fallback = load_maintenance_host(&shared).unwrap().unwrap();
        assert_eq!(fallback.state(), &state);
        assert_eq!(
            super::super::browser_session_store::session_snapshot_read_count() - before,
            1
        );
    }

    #[test]
    fn startup_reaper_preserves_alice_when_bob_expires_and_closes_after_renewed_deadline() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(&legacy_path, serde_json::json!({"profiles":{"work":{"id":"work","name":"Work","userDataDir":directory.0.join("work"),"profileClass":"durable_named"}}}).to_string()).unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: vec![],
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 1024,
        };
        let mut initial = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy_path)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            config.clone(),
        )
        .unwrap();
        let opened = initial
            .open(OpenBrowserSession::exact_profile("alice", "work", 1_000))
            .unwrap();
        let tab_id = initial
            .tab_for_navigation(&opened.session_id, 1_000)
            .unwrap()
            .tab_id;
        agent_browser_service_model::retain_remote_view_tab_handoff(
            &mut initial.state,
            "startup-handoff",
            &opened.session_id,
            &tab_id,
        )
        .unwrap();
        initial.commit_state().unwrap();
        let bob = initial
            .open(OpenBrowserSession::exact_profile("bob", "work", 1_001))
            .unwrap();
        assert_eq!(opened.browser_id, bob.browser_id);
        let bob_tab = initial.tab_for_navigation(&bob.session_id, 1_001).unwrap();
        drop(initial);
        use crate::connection::stable_time::{fixture_stamp, Fixture};
        let now = std::rc::Rc::new(std::cell::Cell::new(1_000_000));
        let source = now.clone();
        let _time = Fixture::observe_with(move || {
            let utc = source.get();
            let mut stamp = fixture_stamp(utc);
            if utc >= 1_300_001 {
                stamp.epoch = "22222222-2222-4222-8222-222222222222".into();
            }
            Ok(stamp)
        });
        let mut restarted = None;
        let observed = reap_browser_session_host(&mut restarted, || {
            let mut loaded = BrowserSessionHost::load(
                BrowserSessionSqliteStore::open(&directory.0).unwrap(),
                BrowserSessionEffectAdapter::new(FixtureRuntime::default()),
                &legacy_path,
                config,
            )?;
            let before = super::super::browser_session_store::session_snapshot_read_count();
            loaded.refresh_before_ordinary_command()?;
            assert_eq!(
                super::super::browser_session_store::session_snapshot_read_count(),
                before,
                "the first maintenance refresh reloaded the snapshot it just read"
            );
            Ok(Some(loaded))
        })
        .unwrap();
        // A second pass at the same instant has no expiry or publication to do.
        let owner = restarted.as_mut().unwrap();
        let db = rusqlite::Connection::open(owner.persistence.database_path().unwrap()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_idle_reaper_rewrite BEFORE UPDATE ON session_history_rows
            WHEN NEW.json=OLD.json
            BEGIN SELECT RAISE(ABORT,'idle reaper rewrote unchanged session state'); END;
            CREATE TRIGGER reject_idle_reaper_record BEFORE INSERT ON session_records
            WHEN EXISTS(SELECT 1 FROM session_records WHERE collection=NEW.collection
                AND owner=NEW.owner AND key=NEW.key AND json=NEW.json)
            BEGIN SELECT RAISE(ABORT,'idle reaper rewrote an unchanged record'); END;",
        )
        .unwrap();
        let before = super::super::browser_session_store::session_snapshot_read_count();
        owner
            .reap_current()
            .expect("an idle pass must preserve unchanged history");
        assert_eq!(
            super::super::browser_session_store::session_snapshot_read_count() - before,
            0,
            "an unchanged idle pass must not read the whole session"
        );
        db.execute_batch(
            "DROP TRIGGER reject_idle_reaper_rewrite; DROP TRIGGER reject_idle_reaper_record",
        )
        .unwrap();
        let host = restarted
            .as_ref()
            .expect("restart reaping must load retained ownership without a client request");
        assert!(!host
            .state
            .idle_closed_browsers
            .contains_key(&opened.browser_id));
        assert!(host.state.sessions.contains_key(&opened.session_id));
        assert!(observed.expired_session_ids.is_empty());
        assert!(observed.closed_browser_ids.is_empty());
        assert!(
            agent_browser_service_model::resolve_remote_view_tab_handoff(
                &host.state,
                "startup-handoff"
            )
            .is_ok()
        );
        assert_eq!(
            BrowserSessionSqliteStore::open(&directory.0)
                .unwrap()
                .load_session_state()
                .unwrap(),
            host.state
        );
        let mut host = restarted.take().unwrap();
        now.set(1_200_000);
        host.manager()
            .unwrap()
            .record_navigation(&opened.session_id, "https://example.test", 2_000)
            .unwrap();
        host.commit_state().unwrap();
        let observed = host.handle_command(&serde_json::json!({
            "action": "browser_session_reap", "activityAtMs": u64::MAX
        }));
        assert_eq!(observed["success"], true, "{observed}");
        assert_eq!(observed["data"]["expiredSessionIds"], serde_json::json!([]));
        drop(host);
        now.set(1_300_001);
        let result = reap_browser_session_host(&mut restarted, || {
            BrowserSessionHost::load(
                BrowserSessionSqliteStore::open(&directory.0).unwrap(),
                BrowserSessionEffectAdapter::new(FixtureRuntime::default()),
                &legacy_path,
                BrowserSessionHostConfig {
                    session_idle_timeout_ms: 300_000,
                    remote_view_desktops: vec![],
                    default_disposable_policy: None,
                    exact_url_history_maximum_bytes: 1024,
                },
            )
            .map(Some)
        })
        .unwrap();
        assert_eq!(result.expired_session_ids, [bob.session_id]);
        assert!(result.closed_browser_ids.is_empty());
        let host = restarted.as_mut().unwrap();
        assert!(host.state.sessions.contains_key(&opened.session_id));
        assert!(host.state.tabs.contains_key(&tab_id));
        assert!(!host.state.tabs.contains_key(&bob_tab.tab_id));
        now.set(1_500_001);
        assert_eq!(
            host.reap_current().unwrap().closed_browser_ids,
            [opened.browser_id]
        );
    }

    #[test]
    fn first_named_task_command_after_restart_attaches_existing_browser() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles": {"work": {
                "id": "work", "name": "Work",
                "userDataDir": directory.0.join("work"),
                "profileClass": "durable_named"
            }}})
            .to_string(),
        )
        .unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: Vec::new(),
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        };
        let (first, tab_id) = {
            let mut host = BrowserSessionHost::load(
                BrowserSessionJsonStore::new(&directory.0),
                BrowserSessionEffectAdapter::new(FixtureRuntime::default()),
                &legacy_path,
                config.clone(),
            )
            .unwrap();
            let opened = host
                .open(OpenBrowserSession::exact_profile("alice", "work", 1_000))
                .unwrap();
            let tab = host.handle_command(&serde_json::json!({
                "action": "browser_session_tab_new", "sessionName": "alice",
                "profileId": "work", "activityAtMs": 1_100
            }));
            assert_eq!(tab["success"], true);
            (opened, tab["data"]["tabId"].as_str().unwrap().to_string())
        };
        let mut restarted = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                attachment_required: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            config.clone(),
        )
        .unwrap();
        let result = restarted
            .execute_managed_command(
                "alice",
                &serde_json::json!({
                    "action": "title", "profileId": "work", "activityAtMs": 1_500
                }),
            )
            .unwrap()
            .unwrap();
        assert_eq!(result["data"]["browserId"], first.browser_id);
        assert_eq!(result["data"]["sessionId"], first.session_id);
        assert_eq!(result["data"]["tabId"], tab_id);
        assert_eq!(restarted.state().browsers.len(), 1);
        assert_eq!(restarted.state().tabs.len(), 1);
        let mut focused = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                attachment_required: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            config.clone(),
        )
        .unwrap();
        let target = focused.state().tabs[&tab_id].target_id.clone();
        let before_focus = focused.state().clone();
        let selected = focused
            .execute_operator_focus(&serde_json::json!({
                "action":"view_focus", "operatorFocus":true,
                "browserId":first.browser_id, "targetId":target, "sessionName":"alice", "focusTiming":true
            }))
            .expect("operator focus must attach the exact live browser after restart");
        assert_eq!(selected["success"], true);
        assert_eq!(selected["data"]["browserId"], first.browser_id);
        assert!(selected["focusStagesMs"]["dispatch"].is_u64());
        assert_eq!(focused.state(), &before_focus);

        let mut unavailable = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: false,
                attachment_required: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            config,
        )
        .unwrap();
        assert_eq!(
            unavailable
                .execute_operator_focus(&serde_json::json!({
                    "action":"view_focus", "operatorFocus":true,
                    "browserId":first.browser_id, "targetId":target, "sessionName":"alice"
                }))
                .unwrap_err(),
            "operator_focus_browser_unavailable"
        );
        assert_eq!(unavailable.state(), &before_focus);
    }

    #[test]
    fn task_tab_close_rejects_a_changed_current_tab_before_effects() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles":{"work":{
            "id":"work","name":"Work","userDataDir":directory.0.join("work"),
            "profileClass":"durable_named"}}})
            .to_string(),
        )
        .unwrap();
        let mut host = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            BrowserSessionHostConfig {
                session_idle_timeout_ms: 300_000,
                remote_view_desktops: Vec::new(),
                default_disposable_policy: None,
                exact_url_history_maximum_bytes: 64 * 1024 * 1024,
            },
        )
        .unwrap();
        let task = host
            .open(OpenBrowserSession::exact_profile("alice", "work", 1_000))
            .unwrap();
        let first = host.new_tab(&task.session_id, 1_100).unwrap();
        // A different client selects another owned tab after MCP selected first.
        let second = host.new_tab(&task.session_id, 1_200).unwrap();
        let before = host.state().clone();
        let stale = host.handle_command(&serde_json::json!({"id":"stale-close",
            "action":"browser_session_tab_close","sessionId":task.session_id,
            "expectedTabId":first.tab_id,"activityAtMs":1_300}));
        assert_eq!(
            stale["success"], false,
            "stale close must not close the current peer"
        );
        assert_eq!(
            stale["error"],
            "browser_session_tab_close_selection_changed"
        );
        assert_eq!(host.state(), &before);
        let exact = host.handle_command(&serde_json::json!({"id":"exact-close",
            "action":"browser_session_tab_close","sessionId":task.session_id,
            "expectedTabId":second.tab_id,"activityAtMs":1_400}));
        assert_eq!(exact["success"], true);
        assert_eq!(exact["data"]["closedTabId"], second.tab_id);
        assert!(host.state().tabs.contains_key(&first.tab_id));
        let legacy = host.handle_command(&serde_json::json!({"id":"legacy-close",
            "action":"browser_session_tab_close","sessionId":task.session_id,"activityAtMs":1_500}));
        assert_eq!(legacy["success"], true);
        assert_eq!(legacy["data"]["closedTabId"], first.tab_id);
    }

    #[test]
    fn headless_managed_tab_retry_replays_without_presentation_and_rejects_closed_target() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles":{"work":{
            "id":"work","name":"Work","userDataDir":directory.0.join("work"),
            "profileClass":"durable_named"}}})
            .to_string(),
        )
        .unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: Vec::new(),
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        };
        let mut host = BrowserSessionHost::load(
            BrowserSessionJsonStore::new(&directory.0),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                ..FixtureRuntime::default()
            }),
            &legacy_path,
            config,
        )
        .unwrap();
        let task = host
            .open(OpenBrowserSession::exact_profile("alice", "work", 1_000))
            .unwrap();
        let command = serde_json::json!({"id":"first","action":"tab_new",
            "tabRequestId":"stable-key","activityAtMs":1_100});
        let first = host
            .execute_managed_command("alice", &command)
            .unwrap()
            .unwrap();
        assert!(first["browserSession"]["handoffId"].is_null());
        let mut retry = command.clone();
        retry["id"] = "retry".into();
        let replay = host
            .execute_managed_command("alice", &retry)
            .unwrap()
            .unwrap();
        assert_eq!(first["data"]["tabId"], replay["data"]["tabId"]);
        assert_eq!(host.state.tabs.len(), 1);
        host.close_current_tab(&task.session_id, 1_200).unwrap();
        assert_eq!(
            host.execute_managed_command("alice", &retry).unwrap_err(),
            "browser_session_tab_request_target_closed"
        );
        assert!(host.state.tabs.is_empty());
    }

    #[test]
    fn ordinary_task_open_refreshes_peer_changes_without_losing_or_replaying_tasks() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles":{"work":{
                "id":"work", "name":"Work", "userDataDir":directory.0.join("work"),
                "profileClass":"durable_named"
            }}})
            .to_string(),
        )
        .unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: Vec::new(),
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        };
        let mut stale = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy_path)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                next_tab: 10,
                ..Default::default()
            }),
            &legacy_path,
            config.clone(),
        )
        .unwrap();
        let mut peer = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open(&directory.0).unwrap(),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                ..Default::default()
            }),
            &legacy_path,
            config,
        )
        .unwrap();
        let bob = peer
            .open(OpenBrowserSession::exact_profile("bob", "work", 1_000))
            .unwrap();
        let bob_acquired = peer.tab_for_navigation(&bob.session_id, 1_100).unwrap();
        let bob_session = peer.state().sessions[&bob.session_id].clone();
        let bob_tab = peer.state().tabs[&bob_acquired.tab_id].clone();
        let command = serde_json::json!({"action":"browser_session_open",
            "sessionName":"alice", "profileId":"work", "activityAtMs":2_000});
        let opened = stale.handle_command(&command);
        assert_eq!(opened["success"], true, "{opened}");
        let alice_id = opened["data"]["sessionId"].as_str().unwrap();
        assert_eq!(stale.state().sessions[&bob.session_id], bob_session);
        assert_eq!(stale.state().tabs[&bob_acquired.tab_id], bob_tab);
        let replay = stale.handle_command(&command);
        assert_eq!(replay["data"]["sessionId"], alice_id);
        let navigated = stale
            .handle_command(&serde_json::json!({"action":"browser_session_navigate",
            "sessionId":alice_id, "url":"https://synthetic.example/alice", "activityAtMs":2_100}));
        assert_eq!(navigated["success"], true, "{navigated}");
        assert_eq!(stale.state().browsers.len(), 1);
        assert_eq!(stale.state().tabs.len(), 2);
        let closed = stale.handle_command(&serde_json::json!({"action":"browser_session_close",
            "sessionName":"alice", "profileId":"work", "activityAtMs":3_000}));
        assert_eq!(closed["success"], true, "{closed}");
        assert_eq!(stale.state().sessions[&bob.session_id], bob_session);
        assert_eq!(stale.state().tabs[&bob_acquired.tab_id], bob_tab);
        assert_eq!(stale.state().tabs.len(), 1);
    }

    #[test]
    fn ordinary_refresh_reconciles_unpublished_navigation_after_peer_advances() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({"profiles":{"work":{
                "id":"work", "name":"Work", "userDataDir":directory.0.join("work"),
                "profileClass":"durable_named"
            }}})
            .to_string(),
        )
        .unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: Vec::new(),
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        };
        let attempts = std::rc::Rc::new(std::cell::Cell::new(0));
        let mut uncertain = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open_or_migrate(&directory.0, &legacy_path)
                .unwrap()
                .0,
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                navigation_failure: true,
                navigation_attempts: attempts.clone(),
                ..Default::default()
            }),
            &legacy_path,
            config.clone(),
        )
        .unwrap();
        let failed =
            uncertain.handle_command(&serde_json::json!({"action":"browser_session_navigate",
            "sessionName":"alice", "profileId":"work", "url":"https://synthetic.example/unknown",
            "activityAtMs":1_000}));
        assert_eq!(failed["error"], "synthetic_navigation_outcome_unknown");
        let task = uncertain
            .state()
            .sessions
            .values()
            .find(|task| task.name == "alice")
            .unwrap()
            .clone();
        let tab = &uncertain.state().tabs[task.current_tab_id.as_ref().unwrap()];
        let operation = agent_browser_service_model::BrowserTaskOperation {
            request_id: "original-uncertain-navigation".into(),
            task_id: task.id.clone(),
            profile_id: task.profile_id.clone(),
            browser_id: task.browser_id.clone(),
            tab_id: tab.id.clone(),
            target_id: tab.target_id.clone(),
            process_pid: uncertain.state().browsers[&task.browser_id].pid,
            process_identity: None,
            control_epoch: 0,
            action: "navigate".into(),
            fingerprint: "synthetic-original".into(),
            state: agent_browser_service_model::BrowserTaskOperationState::Uncertain,
            created_at_ms: 1000,
            completed_at_ms: None,
            evidence_references: Default::default(),
        };
        uncertain
            .state
            .task_operations
            .entry(task.id)
            .or_default()
            .insert(operation.request_id.clone(), operation);
        let held = uncertain.state().clone();
        assert!(!held.task_operations.is_empty());
        let mut peer = BrowserSessionHost::load(
            BrowserSessionSqliteStore::open(&directory.0).unwrap(),
            BrowserSessionEffectAdapter::new(FixtureRuntime {
                live: true,
                initial_tabs: true,
                ..Default::default()
            }),
            &legacy_path,
            config,
        )
        .unwrap();
        peer.open(OpenBrowserSession::exact_profile("bob", "work", 2_000))
            .unwrap();
        let durable = peer.state().clone();
        let continued = uncertain
            .handle_command(&serde_json::json!({"action":"browser_session_open",
            "sessionName":"charlie", "profileId":"work", "activityAtMs":3_000}));
        assert_eq!(
            continued["success"], true,
            "valid independent work must continue: {continued}"
        );
        for (id, operation) in &held.task_operations {
            assert_eq!(uncertain.state().task_operations.get(id), Some(operation));
        }
        for (id, session) in &durable.sessions {
            if session.name != "alice" {
                assert_eq!(uncertain.state().sessions.get(id), Some(session));
            }
        }
        let alice = held
            .sessions
            .values()
            .find(|session| session.name == "alice")
            .unwrap();
        assert_eq!(
            uncertain.state().sessions[&alice.id].current_tab_id,
            alice.current_tab_id
        );
        assert_eq!(
            uncertain.state().tabs[alice.current_tab_id.as_ref().unwrap()],
            held.tabs[alice.current_tab_id.as_ref().unwrap()]
        );
        assert!(uncertain
            .state()
            .sessions
            .values()
            .any(|session| session.name == "charlie"));
        let status =
            uncertain.handle_command(&serde_json::json!({"action":"browser_session_status"}));
        assert_eq!(
            status["success"], true,
            "diagnostics must remain available: {status}"
        );
        assert_eq!(
            attempts.get(),
            1,
            "uncertain navigation must not be replayed"
        );
        assert_eq!(
            BrowserSessionSqliteStore::open(&directory.0)
                .unwrap()
                .load_session_state()
                .unwrap(),
            *uncertain.state()
        );
    }

    #[test]
    fn restart_loads_independent_state_and_reuses_healthy_session() {
        let directory = TempDirectory::new();
        let legacy_path = directory.0.join("state.json");
        fs::write(
            &legacy_path,
            serde_json::json!({
                "profiles": {
                    "work": {
                        "id": "work",
                        "name": "Work",
                        "userDataDir": directory.0.join("work"),
                        "profileClass": "durable_named"
                    }
                },
                "sessions": "ignored legacy contradiction"
            })
            .to_string(),
        )
        .unwrap();
        let config = BrowserSessionHostConfig {
            session_idle_timeout_ms: 300_000,
            remote_view_desktops: Vec::new(),
            default_disposable_policy: None,
            exact_url_history_maximum_bytes: 64 * 1024 * 1024,
        };
        let first = {
            let store = BrowserSessionJsonStore::new(&directory.0);
            let effects = BrowserSessionEffectAdapter::new(FixtureRuntime::default());
            let mut host =
                BrowserSessionHost::load(store, effects, &legacy_path, config.clone()).unwrap();
            host.open(OpenBrowserSession::exact_profile("alice", "work", 1_000))
                .unwrap()
        };

        let store = BrowserSessionJsonStore::new(&directory.0);
        let effects = BrowserSessionEffectAdapter::new(FixtureRuntime {
            launches: 0,
            live: true,
            next_tab: 0,
            ..FixtureRuntime::default()
        });
        let mut restarted = BrowserSessionHost::load(store, effects, &legacy_path, config).unwrap();
        let resumed = restarted
            .open(OpenBrowserSession::exact_profile("alice", "work", 2_000))
            .unwrap();

        assert_eq!(resumed.session_id, first.session_id);
        assert_eq!(resumed.browser_id, first.browser_id);
        assert_eq!(restarted.state().sessions.len(), 1);

        let new_tab = restarted.handle_command(&serde_json::json!({
            "id": "new-alice-tab",
            "action": "browser_session_tab_new",
            "sessionName": "alice",
            "profileId": "work",
            "url": "https://example.test/next",
            "activityAtMs": 2_500
        }));
        assert_eq!(new_tab["success"], true);
        assert_eq!(new_tab["data"]["source"], "explicit_new");
        assert_eq!(new_tab["data"]["url"], "https://example.test/next");
        assert_eq!(restarted.state().tabs.len(), 1);
        assert_eq!(restarted.state().navigation_history.len(), 1);
        restarted.exact_url_history_maximum_bytes = 2;
        restarted
            .record_navigation(
                &first.session_id,
                "https://example.test/compacted",
                1_758_758_400_000,
            )
            .unwrap();
        assert!(restarted.state().navigation_history.is_empty());
        assert_eq!(restarted.state().navigation_daily_summaries.len(), 2);
        assert_eq!(restarted.state().history_compaction_events.len(), 1);
        let persisted = BrowserSessionJsonStore::new(&directory.0)
            .load_session_state()
            .unwrap();
        assert_eq!(persisted, *restarted.state());

        let focus = restarted.handle_command(&serde_json::json!({
            "id": "focus-alice-browser",
            "action": "browser_session_focus",
            "browserId": resumed.browser_id,
            "targetId": "target-1",
            "activityAtMs": 2_600
        }));
        assert_eq!(focus["success"], true);
        assert_eq!(focus["data"]["focused"], true);
        assert_eq!(focus["data"]["maximized"], true);
        assert_eq!(focus["data"]["targetId"], "target-1");

        let snapshot = restarted
            .execute_managed_command(
                "alice",
                &serde_json::json!({
                    "id": "snapshot-alice",
                    "action": "snapshot",
                    "activityAtMs": 2_700
                }),
            )
            .unwrap()
            .expect("alice's active manager session should own the command");
        assert_eq!(snapshot["success"], true);
        assert_eq!(snapshot["data"]["browserId"], resumed.browser_id);
        assert_eq!(snapshot["data"]["tabId"], "tab-1");
        assert_eq!(snapshot["data"]["targetId"], "target-1");
        assert_eq!(snapshot["data"]["sessionId"], first.session_id);
        assert_eq!(snapshot["data"]["sessionName"], "alice");
        assert_eq!(snapshot["data"]["action"], "snapshot");
        assert_eq!(
            restarted
                .state()
                .sessions
                .get(&first.session_id)
                .unwrap()
                .last_activity_at_ms,
            2_700
        );
        assert!(restarted
            .execute_managed_command("bob", &serde_json::json!({ "action": "snapshot" }))
            .unwrap()
            .is_none());

        let close_tab = restarted.handle_command(&serde_json::json!({
            "id": "close-alice-tab",
            "action": "browser_session_tab_close",
            "sessionName": "alice",
            "profileId": "work",
            "activityAtMs": 2_750
        }));
        assert_eq!(close_tab["success"], true);
        assert_eq!(close_tab["data"]["closedTabId"], "tab-1");
        assert!(restarted.state().tabs.is_empty());

        let response = restarted.handle_command(&serde_json::json!({
            "id": "close-alice",
            "action": "browser_session_close",
            "sessionName": "alice",
            "profileId": "work",
            "activityAtMs": 3_000
        }));
        assert_eq!(response["success"], false);
        assert_eq!(response["error"], "browser_session_not_found_by_name:alice");
        assert!(restarted.state().sessions.is_empty());
        assert!(restarted.state().browsers.is_empty());

        // A different persistence owner advances state after this host loaded it.
        // Reconcile the peer advance before the next manager operation.
        let peer = BrowserSessionJsonStore::new(&directory.0);
        let mut newer = peer.load_session_state().unwrap();
        newer.next_session_sequence += 1;
        peer.save_session_state(&newer).unwrap();
        restarted
            .open(OpenBrowserSession::exact_profile("alice", "work", 4_000))
            .unwrap();
        assert!(restarted.state().next_session_sequence >= newer.next_session_sequence);
        assert_eq!(peer.load_session_state().unwrap(), *restarted.state());
    }
}

fn response_identity_tab(
    state: &BrowserSessionState,
    session_id: &str,
) -> Result<serde_json::Value, String> {
    let tab = state
        .sessions
        .get(session_id)
        .and_then(|session| session.current_tab_id.as_ref())
        .ok_or("browser_session_current_tab_missing")?;
    Ok(serde_json::json!(tab))
}

/// Reject malformed creation TTLs before profile registration or browser effects.
fn validate_handoff_ttl(
    command: &serde_json::Value,
    now_ms: u64,
    policy: &agent_browser_service_model::BrowserRetentionPolicy,
) -> Result<(), String> {
    policy.validate()?;
    for ttl in [
        policy.durable_handoff_ttl_ms,
        policy.disposable_handoff_ttl_ms,
    ]
    .into_iter()
    .flatten()
    {
        now_ms
            .checked_add(ttl)
            .ok_or("browser_retention_policy_invalid")?;
    }
    if let Some(value) = command.get("handoffTtlMs") {
        let ttl = value
            .as_u64()
            .filter(|ttl| *ttl > 0)
            .ok_or("remote_view_handoff_ttl_invalid")?;
        now_ms
            .checked_add(ttl)
            .ok_or("remote_view_handoff_ttl_invalid")?;
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
#[path = "browser_session_default_build_tests.rs"]
mod default_build_tests;
