//! Durable cooperative browser control. Native viewing alone never calls this API.
//! Admission and takeover share a short file lock; dispatched effects retain
//! uncertainty through takeover rather than being replayed. Unmanaged CDP/OS
//! controllers must cooperate; this is not an OS input interception mechanism.
use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs::File;
use std::fs::OpenOptions;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};

use agent_browser_service_model::{
    BrowserSessionState, BrowserTaskOperation, BrowserTaskOperationState, ManagedBrowserSession,
    ManagedBrowserTab,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::browser_session_store::BrowserSessionSqliteStore;

#[path = "browser_control_rows.rs"]
mod control_rows;
#[path = "browser_human_handoff.rs"]
mod human_handoff;
pub(super) use control_rows::finish_page;
pub(super) use control_rows::import_migration_control;
use control_rows::Scope;
pub(crate) use human_handoff::{
    begin_handoff, begin_reopened_handoff, handoff_intent, prepare_handoff,
    reconcile_recovered_handoff, recovery_rebind_pending,
};

#[cfg(test)]
pub(crate) use human_handoff::return_handoff;

#[path = "browser_handoff_reopen_control.rs"]
mod reopen_control;
pub(crate) use reopen_control::{attest_reopen_command, preflight as preflight_reopen};

#[cfg(unix)]
#[path = "browser_lost_task_control.rs"]
mod lost_task_control;
#[cfg(all(test, unix))]
pub(crate) use lost_task_control::fixture_guard;
#[cfg(unix)]
pub(crate) use lost_task_control::{binding_guard, retirement_guard, RetirementGuard};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Control {
    pub(crate) epoch: u64,
    pub(crate) human: bool,
    pub(crate) pause_reads: bool,
    pub(crate) awaiting_observation: bool,
    actor: String,
    reason: String,
    flights: BTreeMap<String, String>,
    #[serde(default)]
    owners: BTreeMap<String, (u32, String)>,
    audit: Vec<Value>,
}

pub(crate) fn path(browser_id: &str) -> Result<PathBuf, String> {
    let database = BrowserSessionSqliteStore::default_sqlite_path()?;
    Ok(database
        .parent()
        .ok_or("browser_control_directory_missing")?
        .join(format!(
            "host-control-{:x}.json",
            Sha256::digest(browser_id.as_bytes())
        )))
}

#[cfg(unix)]
fn return_key_path(browser_id: &str) -> Result<PathBuf, String> {
    Ok(path(browser_id)?.with_extension("return-key"))
}

#[cfg(unix)]
fn load_return_key(browser_id: &str) -> Option<agent_browser_lease_authority::CooperativeReadKey> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(return_key_path(browser_id).ok()?)
        .ok()?;
    let metadata = file.metadata().ok()?;
    // SAFETY: geteuid has no arguments or failure path.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
        || metadata.len() > 4096
    {
        return None;
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(4097)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(not(unix))]
fn load_return_key(_browser_id: &str) -> Option<agent_browser_lease_authority::CooperativeReadKey> {
    None
}

// Optional provenance sidecar: failure disables the optimization, never the
// existing control/reconciliation path. Takeover or explicit owner-side
// reconstruction may initialize it under the control lock. Explicit standalone
// return can also prepare it after verifying the original process.
#[cfg(unix)]
fn prepare_return_key(browser_id: &str) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    if load_return_key(browser_id).is_some() {
        return Ok(());
    }
    let key_path = return_key_path(browser_id)?;
    match std::fs::symlink_metadata(&key_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err("browser_control_return_key_unavailable".into()),
    }
    let key = agent_browser_lease_authority::CooperativeReadKey::new()?;
    let bytes = serde_json::to_vec(&key).map_err(|_| "browser_control_return_key_unavailable")?;
    let temporary = key_path.with_extension(format!("{}.return-key.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)
        .map_err(|_| "browser_control_return_key_unavailable")?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| "browser_control_return_key_unavailable")?;
    std::fs::rename(&temporary, &key_path).map_err(|_| "browser_control_return_key_unavailable")?;
    File::open(
        key_path
            .parent()
            .ok_or("browser_control_directory_missing")?,
    )
    .and_then(|directory| directory.sync_all())
    .map_err(|_| "browser_control_return_key_unavailable".to_string())
}

#[cfg(not(unix))]
fn prepare_return_key(_browser_id: &str) -> Result<(), String> {
    Ok(())
}

fn transaction<T>(
    path: &Path,
    update: impl FnOnce(&mut Control) -> Result<T, String>,
) -> Result<T, String> {
    scoped_transaction(path, Scope::Full, update)
}

fn scoped_transaction<T>(
    path: &Path,
    scope: Scope<'_>,
    update: impl FnOnce(&mut Control) -> Result<T, String>,
) -> Result<T, String> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options
        .open(path.with_extension("lock"))
        .map_err(|_| "browser_control_store_unavailable")?;
    lock.lock()
        .map_err(|_| "browser_control_lock_unavailable")?;
    let mut update = Some(update);
    if let Some(result) = control_rows::update_at(path, scope, &mut update)? {
        return Ok(result);
    }
    let mut control = legacy_read(path)?;
    let result = update.ok_or("browser_control_update_missing")?(&mut control)?;
    let bytes = serde_json::to_vec(&control).map_err(|_| "browser_control_encode_failed")?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut output = options
        .open(&temporary)
        .map_err(|_| "browser_control_write_failed")?;
    output
        .write_all(&bytes)
        .map_err(|_| "browser_control_write_failed")?;
    output
        .sync_all()
        .map_err(|_| "browser_control_sync_failed")?;
    std::fs::rename(&temporary, path).map_err(|_| "browser_control_write_failed")?;
    #[cfg(unix)]
    File::open(path.parent().ok_or("browser_control_directory_missing")?)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| "browser_control_sync_failed")?;
    Ok(result)
}

pub(crate) fn read(browser_id: &str) -> Result<Control, String> {
    scoped_read(browser_id, Scope::Full)
}
fn scoped_read(browser_id: &str, scope: Scope<'_>) -> Result<Control, String> {
    let path = path(browser_id)?;
    if let Some(control) = control_rows::read_at(&path, scope)? {
        return Ok(control);
    }
    legacy_read(&path)
}
fn legacy_read(path: &Path) -> Result<Control, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut control = serde_json::from_slice(&bytes)
                .map_err(|_| "browser_control_state_invalid".to_string())?;
            human_handoff::retire_legacy_viewers(&mut control);
            Ok(control)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Control::default()),
        Err(_) => Err("browser_control_read_failed".into()),
    }
}

pub(crate) fn metadata(browser_id: &str) -> Result<Value, String> {
    Ok(control_metadata(&read(browser_id)?))
}

fn control_metadata(control: &Control) -> Value {
    let pending = control
        .flights
        .iter()
        .filter(|(_, state)| {
            !matches!(
                state.as_str(),
                "observed_completed" | "observed_uncertain_no_replay"
            )
        })
        .collect::<Vec<_>>();
    json!({"epoch":control.epoch,"owner":if control.human {"human"} else if control.awaiting_observation {"awaiting_observation"} else {"agent"},
        "pauseReads":control.pause_reads,"cooperativeOnly":true,"actor":control.actor,
        "agentInteractionActive":!control.human && control.flights.values().any(|state| state == "dispatched"),
        "humanCoordination":human_handoff::coordination_metadata(control),
        "pendingOutcomeCount":pending.len(),"pendingOutcomes":pending.iter().take(32).map(|(id,state)|json!({"requestId":id,"state":state})).collect::<Vec<_>>(),"outcomesTruncated":pending.len()>32,"lastChange":control.audit.last()})
}

/// Qualify dispatch scope relative to the requested task. The browser-wide
/// journal remains intact. A distinct tab alone cannot establish independence.
pub(crate) fn task_metadata(
    control: &Control,
    store: &BrowserSessionSqliteStore,
    state: &BrowserSessionState,
    task: &ManagedBrowserSession,
) -> Value {
    let mut metadata = control_metadata(control);
    if let Some(rows) = metadata["pendingOutcomes"].as_array_mut() {
        for row in rows {
            row["dispatchScope"] = peer_checkbox_dispatch(store, state, task, control, row)
                .unwrap_or_else(|| json!({"kind":"browser"}));
        }
    }
    metadata
}

/// A completed CDP checkbox dispatch can be disjoint at the Browser input
/// boundary. The page can still run arbitrary event handlers. Consumers need
/// their own policy, account and site evidence before a receiving effect.
fn peer_checkbox_dispatch(
    store: &BrowserSessionSqliteStore,
    state: &BrowserSessionState,
    task: &ManagedBrowserSession,
    control: &Control,
    flight: &Value,
) -> Option<Value> {
    if control.human || control.awaiting_observation || flight["state"] != "uncertain_no_replay" {
        return None;
    }
    let request_id = flight["requestId"].as_str()?;
    control
        .owners
        .get(request_id)
        .filter(|(pid, start)| *pid > 0 && !start.is_empty())?;
    let original = unique_original(state, request_id).ok().flatten()?;
    if !matches!(original.action.as_str(), "check" | "uncheck")
        || !terminal_dispatch_record(original)
        || original.control_epoch != control.epoch
        || original.task_id == task.id
        || !original_matches_target(store, state, &task.browser_id, original)
    {
        return None;
    }
    let browser = state.browsers.get(&task.browser_id)?;
    let tab = current_task_tab(state, task)?;
    if task.profile_id != browser.profile_id
        || !browser.active_session_ids.contains(&task.id)
        || !browser.active_session_ids.contains(&original.task_id)
        || tab.id == original.tab_id
        || tab.target_id == original.target_id
        || state.tabs.iter().any(|(id, candidate)| {
            candidate.browser_id == browser.id
                && ((candidate.target_id == tab.target_id && id != &tab.id)
                    || (candidate.target_id == original.target_id && id != &original.tab_id))
        })
        || !crate::process_identity::assess_process_ownership(
            original.process_identity.as_ref(),
            crate::process_identity::observe_process(browser.pid),
            crate::process_identity::LegacyProfileProof::Unproven,
        )
        .authorizes_adoption()
    {
        return None;
    }
    Some(
        json!({"kind":"other_target","proof":"terminal_checkbox_dispatch",
        "tabId":tab.id,"targetId":tab.target_id,"processPid":browser.pid}),
    )
}

fn current_task_tab<'a>(
    state: &'a BrowserSessionState,
    task: &ManagedBrowserSession,
) -> Option<&'a ManagedBrowserTab> {
    let tab_id = task.current_tab_id.as_ref()?;
    state.tabs.get(tab_id).filter(|tab| {
        &tab.id == tab_id
            && tab.browser_id == task.browser_id
            && tab.session_id == task.id
            && !tab.target_id.is_empty()
    })
}

/// Original unresolved or explicitly uncertain requests remain useful after
/// reconciliation. These are browser-scoped references, never retry authority.
pub(crate) fn uncertain_operation_references(control: &Control) -> Value {
    let rows = control
        .flights
        .iter()
        .filter(|(_, state)| state.as_str() != "observed_completed");
    let count = rows.clone().count();
    json!({"truncated":count > 32,"operations":rows.take(32)
        .map(|(id, state)| json!({"source":"cooperative_control","scope":"browser",
            "operationId":id,"state":state,"retryAllowed":false})).collect::<Vec<_>>()})
}

pub(crate) fn observation(action: &str) -> bool {
    matches!(
        action,
        "__observe_owned_popup_targets"
            | "url"
            | "title"
            | "snapshot"
            | "screenshot"
            | "native_capture"
            | "native_paste_target"
            | "content"
            | "gettext"
            | "inputvalue"
            | "isvisible"
            | "getattribute"
            | "innerhtml"
            | "styles"
            | "count"
            | "boundingbox"
            | "isenabled"
            | "ischecked"
            | "cookies_get"
            | "storage_get"
            | "console"
            | "errors"
            | "tab_list"
            | "browser_pid"
            | "requests"
            | "request_detail"
            | "desktop_capture"
            | "desktop_evidence_observe"
    )
}
fn status(action: &str) -> bool {
    matches!(
        action,
        "browser_session_status"
            | "browser_session_retention"
            | "service_status"
            | "ping"
            | "status"
            | "browser_control"
            | "browser_session_reconnect"
            | "browser_session_policy"
            | "browser_policy"
    )
}
fn permits(control: &Control, action: &str) -> Result<(), String> {
    if status(action) {
        return Ok(());
    }
    if observation(action) {
        if control.human && control.pause_reads {
            return Err("browser_control_observation_paused: return control or explicitly allow observation".into());
        }
        return Ok(());
    }
    if control.human {
        return Err("browser_control_human: explicitly return control before automation".into());
    }
    if control.awaiting_observation {
        return Err("browser_control_fresh_observation_required: observe the retained task with browser_continue or Native capture, then continue; reconcile any original uncertain dispatch without replay".into());
    }
    Ok(())
}

pub(crate) fn check(browser_id: &str, action: &str) -> Result<(), String> {
    permits(&scoped_read(browser_id, Scope::Gate)?, action)
}
/// Explicit return observation uses the existing caller's authority and exact
/// retained target. This read exception never transfers ownership or permits input.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReturnObservation {
    browser_id: String,
    task_id: String,
    profile_id: String,
    target_id: String,
    expected_epoch: u64,
    actor: String,
    reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    attestation: String,
}

fn validate_attribution(actor: &str, reason: &str) -> Result<(), String> {
    if actor.trim().is_empty()
        || actor.len() > 160
        || reason.trim().is_empty()
        || reason.len() > 320
    {
        return Err("browser_control_attribution_required".into());
    }
    Ok(())
}

fn flight_clear(control: &Control) -> bool {
    !control
        .flights
        .values()
        .any(|state| state == "dispatched" || state == "uncertain_in_flight")
}

/// Explicit standalone return may prepare missing observation provenance only
/// after the public adapter verifies the original process. This keeps existing
/// human control and epoch intact until the same target has been observed.
pub(crate) fn prepare_standalone_return(
    browser_id: &str,
    expected: u64,
    actor: &str,
    reason: &str,
) -> Result<(), String> {
    validate_attribution(actor, reason)?;
    transaction(&path(browser_id)?, |control| {
        if control.epoch != expected {
            return Err("browser_control_epoch_changed".into());
        }
        human_handoff::ordinary_return_allowed(control)?;
        if !control.human || control.awaiting_observation || !flight_clear(control) {
            return Err("browser_control_return_observation_unavailable".into());
        }
        prepare_return_key(browser_id)
    })
}

/// Eligibility is read-only; ordinary automation remains human-held until the
/// post-observation commit. Legacy awaiting/flight states use existing recovery.
pub(crate) fn eligible_return_observation(
    browser_id: &str,
    expected: u64,
    actor: &str,
    reason: &str,
) -> Result<bool, String> {
    validate_attribution(actor, reason)?;
    let control = read(browser_id)?;
    if control.epoch != expected {
        return Err("browser_control_epoch_changed".into());
    }
    human_handoff::ordinary_return_allowed(&control)?;
    Ok(control.human
        && !control.awaiting_observation
        && flight_clear(&control)
        && load_return_key(browser_id).is_some())
}

fn return_observation_payload(proof: &ReturnObservation) -> Result<Vec<u8>, String> {
    let mut unsigned = proof.clone();
    unsigned.attestation.clear();
    serde_json::to_vec(&unsigned)
        .map_err(|_| "browser_control_return_observation_scope_invalid".into())
}

/// Only the trusted control adapter emits the scoped attestation. Ordinary URL
/// callers cannot manufacture this exception from public status metadata.
pub(crate) fn attest_return_observation(value: Value) -> Result<Value, String> {
    let mut proof: ReturnObservation = serde_json::from_value(value)
        .map_err(|_| "browser_control_return_observation_scope_invalid")?;
    if !eligible_return_observation(
        &proof.browser_id,
        proof.expected_epoch,
        &proof.actor,
        &proof.reason,
    )? {
        return Err("browser_control_return_observation_unavailable".into());
    }
    let key = load_return_key(&proof.browser_id)
        .ok_or("browser_control_return_observation_unavailable")?;
    proof.attestation = key.attest(&return_observation_payload(&proof)?);
    serde_json::to_value(proof)
        .map_err(|_| "browser_control_return_observation_scope_invalid".into())
}

/// Standalone return uses the existing managed process identity. A signed
/// observation remains task-bound and cannot adopt a replacement process.
fn standalone_return_process_is_current(
    state: &BrowserSessionState,
    browser: &agent_browser_service_model::ManagedBrowserInstance,
) -> bool {
    use super::browser_session_store::BrowserSessionSqliteStore;
    let Ok(path) = BrowserSessionSqliteStore::default_sqlite_path() else {
        return false;
    };
    let Ok(store) = BrowserSessionSqliteStore::open_read_only(&path) else {
        return false;
    };
    let Some(original) = store.original_browser_identity(state, browser) else {
        return false;
    };
    crate::process_identity::assess_process_ownership(
        Some(&original),
        crate::process_identity::observe_process(browser.pid),
        crate::process_identity::LegacyProfileProof::Unproven,
    )
    .authorizes_adoption()
}

fn authorize_return_observation(
    state: &BrowserSessionState,
    command: &Value,
) -> Result<(), String> {
    let invalid = || "browser_control_return_observation_scope_invalid".to_string();
    let proof: ReturnObservation =
        serde_json::from_value(command["hostControlReturnObservation"].clone())
            .map_err(|_| invalid())?;
    let task = state.sessions.get(&proof.task_id).ok_or_else(invalid)?;
    let browser = state.browsers.get(&proof.browser_id).ok_or_else(invalid)?;
    let tab_id = task.current_tab_id.as_ref().ok_or_else(invalid)?;
    let tab = state.tabs.get(tab_id).ok_or_else(invalid)?;
    if command["action"] != "url"
        || command["hostControlFreshObservation"] != true
        || command["sessionName"].as_str() != Some(task.name.as_str())
        || command["sessionId"].as_str() != Some(proof.task_id.as_str())
        || command["targetId"].as_str() != Some(proof.target_id.as_str())
        || task.id != proof.task_id
        || task.browser_id != proof.browser_id
        || task.profile_id != proof.profile_id
        || browser.id != proof.browser_id
        || browser.profile_id != proof.profile_id
        || tab.id != *tab_id
        || tab.browser_id != proof.browser_id
        || tab.session_id != proof.task_id
        || tab.target_id != proof.target_id
        || (!state.host_bindings.contains_key(&proof.task_id)
            && (command["retainedTaskOnly"] != true
                || !standalone_return_process_is_current(state, browser)))
        || command
            .get("browserId")
            .is_some_and(|id| id.as_str() != Some(proof.browser_id.as_str()))
        || command
            .get("profileId")
            .is_some_and(|id| id.as_str() != Some(proof.profile_id.as_str()))
    {
        return Err(invalid());
    }
    let key = load_return_key(&proof.browser_id).ok_or_else(invalid)?;
    if !key.verify(&return_observation_payload(&proof)?, &proof.attestation) {
        return Err(invalid());
    }
    if !eligible_return_observation(
        &proof.browser_id,
        proof.expected_epoch,
        &proof.actor,
        &proof.reason,
    )? {
        return Err("browser_control_return_observation_unavailable".into());
    }
    Ok(())
}

/// Commit only after the caller freshly observed and rechecked the same target.
/// Epoch and unresolved-flight checks run again under the ordinary control lock.
pub(crate) fn commit_observed_return(
    browser_id: &str,
    expected: u64,
    actor: &str,
    reason: &str,
) -> Result<u64, String> {
    validate_attribution(actor, reason)?;
    transaction(&path(browser_id)?, |control| {
        if control.epoch != expected {
            return Err("browser_control_epoch_changed".into());
        }
        human_handoff::ordinary_return_allowed(control)?;
        if !control.human || control.awaiting_observation || !flight_clear(control) {
            return Err("browser_control_return_observation_unavailable".into());
        }
        control.epoch = control
            .epoch
            .checked_add(1)
            .ok_or("browser_control_epoch_exhausted")?;
        control.human = false;
        control.pause_reads = false;
        control.awaiting_observation = false;
        control.actor = actor.into();
        control.reason = reason.into();
        control.audit.push(
            json!({"epoch":control.epoch,"operation":"return","actor":actor,"reason":reason}),
        );
        Ok(control.epoch)
    })
}

pub(crate) fn check_state(
    state: &BrowserSessionState,
    name: &str,
    command: &Value,
) -> Result<(), String> {
    if command.get("hostControlReopen").is_some() {
        return reopen_control::authorize(state, command);
    }
    if command.get("hostControlReturnObservation").is_some() {
        return authorize_return_observation(state, command);
    }
    let action = command["action"].as_str().unwrap_or_default();
    let name = command["sessionName"].as_str().unwrap_or(name);
    for task in state.sessions.values().filter(|task| {
        task.name == name
            || command["sessionId"].as_str() == Some(task.id.as_str())
            || command["browserId"].as_str() == Some(task.browser_id.as_str())
            || command["profileId"].as_str() == Some(task.profile_id.as_str())
            || command["runtimeProfile"].as_str() == Some(task.profile_id.as_str())
    }) {
        check(&task.browser_id, action)?;
    }
    Ok(())
}

/// Takeover requires an exact current epoch and attributable actor. Overrides
/// use the caller's existing authority and remain scoped to the addressed browser.
pub(crate) fn change(
    browser_id: &str,
    operation: &str,
    expected: u64,
    actor: &str,
    reason: &str,
    pause_reads: bool,
) -> Result<u64, String> {
    if actor.trim().is_empty()
        || actor.len() > 160
        || reason.trim().is_empty()
        || reason.len() > 320
    {
        return Err("browser_control_attribution_required".into());
    }
    transaction(&path(browser_id)?, |control| {
        if control.epoch != expected {
            return Err("browser_control_epoch_changed".into());
        }
        if operation == "return" {
            human_handoff::ordinary_return_allowed(control)?;
        }
        match operation {
            "takeover" => {
                // Best effort only: unavailable private provenance retains the
                // legacy return lane, without changing the control JSON schema.
                let _ = prepare_return_key(browser_id);
                control.human = true;
                control.pause_reads = pause_reads;
                control.awaiting_observation = false;
                for outcome in control
                    .flights
                    .values_mut()
                    .filter(|outcome| outcome.as_str() == "dispatched")
                {
                    *outcome = "uncertain_in_flight".into();
                }
            }
            "return" | "override" => {
                control.human = false;
                control.pause_reads = false;
                control.awaiting_observation = true;
            }
            _ => return Err("browser_control_operation_invalid".into()),
        }
        control.epoch = control
            .epoch
            .checked_add(1)
            .ok_or("browser_control_epoch_exhausted")?;
        control.actor = actor.into();
        control.reason = reason.into();
        control.audit.push(
            json!({"epoch":control.epoch,"operation":operation,"actor":actor,"reason":reason}),
        );
        Ok(control.epoch)
    })
}

/// Hold a fixture browser through the explicit public takeover operation.
/// Opening or issuing a handoff is only an invitation and never does this.
#[cfg(test)]
pub(crate) fn takeover_fixture(browser_id: &str) -> u64 {
    let epoch = read(browser_id).unwrap().epoch;
    change(
        browser_id,
        "takeover",
        epoch,
        "fixture-human",
        "Explicit takeover before assistance",
        true,
    )
    .unwrap()
}

pub(crate) fn observed(browser_id: &str, expected: u64) -> Result<(), String> {
    transaction(&path(browser_id)?, |control| {
        if control.epoch != expected || control.human || !control.awaiting_observation {
            return Err("browser_control_epoch_changed".into());
        }
        if control
            .flights
            .values()
            .any(|state| state == "dispatched" || state == "uncertain_in_flight")
        {
            return Err("browser_control_in_flight_requires_reconciliation".into());
        }
        control.awaiting_observation = false;
        Ok(())
    })
}

fn unique_original<'a>(
    state: &'a BrowserSessionState,
    request_id: &str,
) -> Result<Option<&'a BrowserTaskOperation>, String> {
    let mut candidates = state
        .task_operations
        .iter()
        .filter_map(|(task_id, rows)| rows.get(request_id).map(|original| (task_id, original)));
    let Some((task_id, original)) = candidates.next() else {
        return Ok(None);
    };
    if &original.task_id != task_id
        || original.request_id != request_id
        || candidates.next().is_some()
    {
        return Err("browser_control_original_operation_ambiguous".into());
    }
    Ok(Some(original))
}

fn original_matches_target(
    store: &BrowserSessionSqliteStore,
    state: &BrowserSessionState,
    browser_id: &str,
    original: &BrowserTaskOperation,
) -> bool {
    let Some(task) = state.sessions.get(&original.task_id) else {
        return false;
    };
    let Some(browser) = state.browsers.get(browser_id) else {
        return false;
    };
    let Some(tab) = current_task_tab(state, task) else {
        return false;
    };
    original.browser_id == browser_id
        && browser.id == browser_id
        && browser.profile_id == task.profile_id
        && task.id == original.task_id
        && task.browser_id == browser_id
        && original.profile_id == task.profile_id
        && tab.id == original.tab_id
        && tab.target_id == original.target_id
        && original.process_pid == browser.pid
        && original.process_identity.is_some()
        && store.original_browser_identity(state, browser) == original.process_identity
}

/// The owner completion marker is diagnostic bookkeeping. Only the independent
/// control flight transition can establish that the dispatcher returned.
fn terminal_dispatch_record(original: &BrowserTaskOperation) -> bool {
    original.state == BrowserTaskOperationState::Uncertain && original.completed_at_ms.is_some()
}

/// Read-first admission: terminal ordinary requests may use existing completion proof;
/// all other uncertainty requires positive dispatcher absence or PID reuse.
fn reconcile_ready(
    browser_id: &str,
    caller_task_id: &str,
    control: &Control,
    expected: u64,
    request_id: &str,
) -> Result<(), String> {
    if control.epoch != expected {
        return Err("browser_control_epoch_changed".into());
    }
    if control.human {
        return Err("browser_control_human".into());
    }
    let outcome = control
        .flights
        .get(request_id)
        .ok_or("browser_control_request_missing")?;
    if !matches!(
        outcome.as_str(),
        "dispatched" | "uncertain_in_flight" | "uncertain_no_replay"
    ) {
        return Err("browser_control_outcome_already_observed".into());
    }
    let (pid, start) = control
        .owners
        .get(request_id)
        .filter(|(pid, start)| *pid > 0 && !start.is_empty())
        .ok_or("browser_control_dispatch_owner_unknown")?;
    let path = BrowserSessionSqliteStore::default_sqlite_path()?;
    let store = BrowserSessionSqliteStore::open_read_only(&path)?;
    let state = store.load_session_state()?;
    let original = unique_original(&state, request_id)?;
    let caller_matches = original.is_none_or(|original| {
        original.task_id == caller_task_id
            && original.control_epoch <= expected
            && original_matches_target(&store, &state, browser_id, original)
    });
    // Historical originals keep their earlier epoch across human takeover and
    // return. A private input still needs positive dispatcher absence.
    if outcome == "uncertain_no_replay"
        && caller_matches
        && original.is_some_and(|original| {
            super::browser_task_operations::eligible_action(&original.action)
                && terminal_dispatch_record(original)
        })
    {
        return Ok(());
    }
    let dispatcher_absent = match crate::process_identity::observe_process(*pid) {
        crate::process_identity::ProcessObservation::Missing => true,
        crate::process_identity::ProcessObservation::Observed(process) => process
            .start_token
            .as_ref()
            .is_some_and(|actual| actual != start),
        _ => false,
    };
    if !dispatcher_absent {
        return Err("browser_control_dispatch_still_in_flight".into());
    }
    // Process exit proves quiescence, even for legacy control-only records.
    // When the original is available, it still binds reconciliation to its task.
    if !caller_matches {
        return Err("browser_control_original_operation_scope_changed".into());
    }
    Ok(())
}

/// Check the retained original before a fresh existing-target observation.
/// No history or control state is changed by this preflight.
pub(crate) fn check_reconcile(
    browser_id: &str,
    caller_task_id: &str,
    expected: u64,
    request_id: &str,
) -> Result<(), String> {
    reconcile_ready(
        browser_id,
        caller_task_id,
        &read(browser_id)?,
        expected,
        request_id,
    )
}

/// The public caller first observes the same existing page and process. Commit
/// an attributable observation of uncertainty without replay or epoch changes.
pub(crate) fn reconcile(
    browser_id: &str,
    caller_task_id: &str,
    expected: u64,
    request_id: &str,
    actor: &str,
    reason: &str,
) -> Result<(), String> {
    validate_attribution(actor, reason)?;
    transaction(&path(browser_id)?, |control| {
        reconcile_ready(browser_id, caller_task_id, control, expected, request_id)?;
        if control.flights.iter().any(|(id, state)| {
            id != request_id && matches!(state.as_str(), "dispatched" | "uncertain_in_flight")
        }) {
            return Err("browser_control_in_flight_requires_reconciliation".into());
        }
        control
            .flights
            .insert(request_id.into(), "observed_uncertain_no_replay".into());
        control.awaiting_observation = false;
        control.audit.push(json!({"epoch":control.epoch,"operation":"reconcile","requestId":request_id,"actor":actor,"reason":reason}));
        Ok(())
    })
}

pub(crate) struct Admission {
    path: PathBuf,
    id: String,
    observation_epoch: Option<u64>,
    /// The runtime store holds this request's original and refuses a repeat.
    recorded: bool,
}
impl Admission {
    pub(crate) fn undispatched(self) -> Result<(), String> {
        if self.observation_epoch.is_some() {
            return Ok(());
        }
        scoped_transaction(&self.path, Scope::Flight(&self.id), |control| {
            control.flights.remove(&self.id);
            control.owners.remove(&self.id);
            Ok(())
        })
    }
    pub(crate) fn finish(self, success: bool) -> Result<(), String> {
        let scope = if self.observation_epoch.is_some() {
            Scope::Full
        } else {
            Scope::Flight(&self.id)
        };
        scoped_transaction(&self.path, scope, |control| {
            if let Some(expected) = self.observation_epoch {
                if success && control.epoch == expected && !control.human && flight_clear(control) {
                    control.awaiting_observation = false;
                    control
                        .audit
                        .push(json!({"epoch":expected,"operation":"fresh_page_observation"}));
                }
                return Ok(());
            }
            control.flights.insert(
                self.id.clone(),
                if success {
                    "observed_completed"
                } else {
                    "uncertain_no_replay"
                }
                .into(),
            );
            // A finished entry only refuses a repeat. Drop it when the stored
            // original already does that, or this file grows with every action.
            // Only recorded actions have versioned request IDs.
            control.flights.retain(|id, state| {
                state != "observed_completed"
                    || !(self.recorded && *id == self.id
                        || super::browser_task_operation_retention::generation(id).is_some())
            });
            let Control {
                flights, owners, ..
            } = control;
            owners.retain(|id, _| flights.contains_key(id));
            Ok(())
        })
    }
}
/// Each cooperating route calls this immediately before actual page dispatch.
pub(crate) fn admit(browser_id: &str, action: &str, id: &str) -> Result<Option<Admission>, String> {
    if status(action) || observation(action) {
        let control = scoped_read(browser_id, Scope::Gate)?;
        permits(&control, action)?;
        // Only an actual successful page/capture result may satisfy freshness;
        // process/status proof and passive metadata never do.
        if control.awaiting_observation
            && !control.human
            && matches!(
                action,
                "url"
                    | "snapshot"
                    | "screenshot"
                    | "content"
                    | "native_capture"
                    | "desktop_capture"
                    | "desktop_evidence_observe"
            )
        {
            return Ok(Some(Admission {
                path: path(browser_id)?,
                id: String::new(),
                observation_epoch: Some(control.epoch),
                recorded: false,
            }));
        }
        return Ok(None);
    }
    admit_mutation(browser_id, action, id, None)
}

/// Only the owned whole-browser lifecycle path may call this, after validating
/// process custody, peer isolation, attribution and close policy. Closing is not
/// a page observation or a return of an interactive invitation.
pub(crate) fn admit_owned_browser_close(
    browser_id: &str,
    id: &str,
    actor: &str,
    reason: &str,
) -> Result<Option<Admission>, String> {
    validate_attribution(actor, reason)?;
    admit_mutation(
        browser_id,
        "browser_session_close",
        id,
        Some((actor, reason)),
    )
}

fn dispatch_owner() -> Result<String, String> {
    match crate::process_identity::observe_process(std::process::id()) {
        crate::process_identity::ProcessObservation::Observed(process) => process
            .start_token
            .ok_or_else(|| "browser_control_dispatch_owner_unknown".to_owned()),
        _ => Err("browser_control_dispatch_owner_unknown".into()),
    }
}

fn admit_mutation(
    browser_id: &str,
    action: &str,
    id: &str,
    owned_close: Option<(&str, &str)>,
) -> Result<Option<Admission>, String> {
    let path = path(browser_id)?;
    let id = if id.is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        id.to_string()
    };
    let owner = dispatch_owner()?;
    let scope = if owned_close.is_some() {
        Scope::Full
    } else {
        Scope::Flight(&id)
    };
    scoped_transaction(&path, scope, |control| {
        if owned_close.is_none() {
            permits(control, action)?;
        }
        if control.flights.contains_key(&id) {
            return Err("browser_control_request_already_dispatched: inspect retained outcome; do not replay".into());
        }
        if let Some((actor, reason)) = owned_close {
            control.audit.push(json!({"epoch":control.epoch,
                "operation":"owned_browser_close", "actor":actor,
                "reason":reason, "requestId":id}));
        }
        control.flights.insert(id.clone(), "dispatched".into());
        control
            .owners
            .insert(id.clone(), (std::process::id(), owner));
        Ok(())
    })?;
    Ok(Some(Admission {
        path,
        id,
        observation_epoch: None,
        recorded: false,
    }))
}

/// Last managed-runtime admission, before target activation or special operator
/// routes. Runtime-owned inner action dispatch performs check-only admission.
pub(crate) fn guarded(
    browser_id: &str,
    command: &Value,
    run: impl FnOnce() -> Result<Value, String>,
) -> Result<Value, String> {
    let mut addressed = command.clone();
    addressed["browserId"] = json!(browser_id);
    let admission = admit_command_at(None, None, &addressed, false, cdp_input(&addressed))?;
    let result = run();
    if let Some(mut admission) = admission {
        admission.recorded = command.get("taskOperationExpected").is_some();
        if result
            .as_ref()
            .is_ok_and(|value| value["data"]["confirmation_required"] == true)
        {
            admission.undispatched()?;
        } else if matches!(
            command["action"].as_str(),
            Some("click" | "fill" | "evaluate")
        ) && command["taskOperationExpected"]["dispatchSeal"].is_string()
            && command["taskOperationExpected"]["requestId"] == admission.id
            && result.as_ref().is_ok_and(|value| value["success"] == true)
        {
            // The owner releases this flight in the sealed outcome transaction.
            // A lost reply keeps the dispatch visible for recovery.
            return result;
        } else {
            let actual_observation = admission.observation_epoch.is_none()
                || result.as_ref().is_ok_and(|value| {
                    value["urlObserved"] != false && value["data"]["urlObserved"] != false
                });
            admission.finish(
                actual_observation && result.as_ref().is_ok_and(|value| value["success"] != false),
            )?;
        }
    }
    result
}

/// CDP implements these gestures without consulting the native input owner.
/// Locator commands default to click and can also request pure observations.
pub(crate) fn cdp_input(command: &Value) -> bool {
    match command["action"].as_str().unwrap_or_default() {
        "getbyrole" | "getbytext" | "getbylabel" | "getbyplaceholder" | "getbyalttext"
        | "getbytitle" | "getbytestid" | "nth" => matches!(
            command["subaction"].as_str().unwrap_or("click"),
            "click" | "fill" | "check" | "uncheck" | "hover"
        ),
        "wait" => executable_wait(command),
        "waitforfunction" | "auth_login" | "download" | "diff_url" | "file_transfer" => true,
        "dialog" => command["response"] != "status",
        "clipboard" => matches!(
            command
                .get("subAction")
                .or_else(|| command.get("operation"))
                .and_then(Value::as_str),
            Some("copy" | "paste" | "write")
        ),
        "dependent_batch" => command["commands"].as_array().is_some_and(|commands| {
            commands.iter().any(|step| {
                let action = step["action"].as_str().unwrap_or_default();
                super::dependent_batch::nested_batch_allowed(action) && cdp_input(step)
            })
        }),
        "ui_action" => command["uiAction"]["steps"]
            .as_array()
            .is_some_and(|steps| {
                steps.iter().any(|step| match step["type"].as_str() {
                    Some(
                        "click" | "semantic_click" | "fill" | "type" | "select" | "focus" | "clear"
                        | "menu_select",
                    ) => true,
                    Some("dialog") => {
                        matches!(step["response"].as_str(), Some("accept" | "dismiss"))
                    }
                    Some("wait") => executable_wait(step),
                    _ => false,
                })
            }),
        "navigate" | "back" | "forward" | "reload" | "setcontent" | "addscript"
        | "addinitscript" | "click" | "dblclick" | "fill" | "type" | "press" | "hover"
        | "scroll" | "select" | "check" | "uncheck" | "mouse" | "keyboard" | "drag"
        | "multiselect" | "focus" | "clear" | "selectall" | "scrollintoview" | "dispatch"
        | "tap" | "setvalue" | "upload" | "wheel" | "swipe" | "input_mouse" | "input_keyboard"
        | "input_touch" | "keydown" | "keyup" | "inserttext" | "mousemove" | "mousedown"
        | "mouseup" | "evaluate" | "evalhandle" => true,
        _ => false,
    }
}

// Match the wait handler's precedence: a selector, text or URL does not evaluate JavaScript.
fn executable_wait(command: &Value) -> bool {
    command["function"].is_string()
        && ["text", "selector", "url"]
            .iter()
            .all(|key| !command[*key].is_string())
}

/// Join a daemon lane/PID to the same durable hosted-browser identity.
pub(crate) fn admit_command(
    name: Option<&str>,
    pid: Option<u32>,
    command: &Value,
    check_only: bool,
) -> Result<Option<Admission>, String> {
    admit_command_at(name, pid, command, check_only, false)
}

/// The physical CDP route observes the switch once immediately before its input.
pub(crate) fn admit_command_at(
    name: Option<&str>,
    pid: Option<u32>,
    command: &Value,
    check_only: bool,
    check_automation_input: bool,
) -> Result<Option<Admission>, String> {
    let name = command["sessionName"].as_str().or(name);
    let Some(state) = BrowserSessionSqliteStore::dispatch_state_read_only(command)? else {
        if command.get("hostControlReopen").is_some() {
            return Err("browser_handoff_reopen_scope_invalid".into());
        }
        if command.get("hostControlReturnObservation").is_some() {
            return Err("browser_control_return_observation_scope_invalid".into());
        }
        return Ok(None);
    };
    super::browser_host_reconnect::check_state(&state, name.unwrap_or_default(), command)?;
    super::browser_host_policy::check_state(&state, name.unwrap_or_default(), command)?;
    if command.get("hostControlReopen").is_some() {
        reopen_control::authorize(&state, command)?;
        return Ok(None);
    }
    if command.get("hostControlReturnObservation").is_some() {
        authorize_return_observation(&state, command)?;
        return Ok(None);
    }
    let browser = state.sessions.values().find(|task| {
        name == Some(task.name.as_str())
            || name == Some(task.id.as_str())
            || command["sessionId"].as_str() == Some(task.id.as_str())
            || command["browserId"].as_str() == Some(task.browser_id.as_str())
            || state
                .browsers
                .get(&task.browser_id)
                .is_some_and(|browser| Some(browser.pid) == pid)
    });
    let Some(task) = browser else {
        return Ok(None);
    };
    if check_automation_input {
        let input = super::browser_session_remote_view::desktop_automation_input(
            &state,
            &task.browser_id,
            "automation_status",
        )?;
        if let Some(input) = input.filter(|input| !input.enabled()) {
            if command.get("taskOperationExpected").is_some() {
                super::browser_task_operations::record_blocked_automation(command, &input)?;
            }
            return Err(super::browser_session_remote_view::AUTOMATION_INPUT_BLOCKED.into());
        }
    }
    if check_only {
        check(
            &task.browser_id,
            command["action"].as_str().unwrap_or_default(),
        )?;
        return Ok(None);
    }
    admit(
        &task.browser_id,
        command["action"].as_str().unwrap_or_default(),
        command["id"].as_str().unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn takeover_blocks_mutations_and_optionally_reads() {
        let control = Control {
            human: true,
            ..Default::default()
        };
        assert!(permits(&control, "click").is_err());
        assert!(permits(&control, "evaluate").is_err());
        assert!(permits(&control, "url").is_ok());
        assert!(permits(
            &Control {
                pause_reads: true,
                ..control.clone()
            },
            "snapshot"
        )
        .is_err());
        assert!(permits(&control, "browser_session_status").is_ok());
        assert!(permits(&control, "browser_session_attach").is_err());
    }
    #[test]
    fn view_only_default_does_not_pause() {
        assert!(permits(&Control::default(), "click").is_ok());
        assert!(permits(
            &Control {
                awaiting_observation: true,
                ..Default::default()
            },
            "click"
        )
        .is_err());
    }
    #[test]
    fn durable_journal_retains_pending_and_epoch() {
        let directory = std::env::temp_dir().join(format!("control-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("state.json");
        transaction(&path, |c| {
            c.human = true;
            c.epoch = 3;
            c.flights
                .insert("effect".into(), "uncertain_in_flight".into());
            Ok(())
        })
        .unwrap();
        let loaded: Control = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(loaded.human);
        assert_eq!(loaded.epoch, 3);
        assert_eq!(loaded.flights["effect"], "uncertain_in_flight");
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::test_utils::EnvGuard;
    fn fixture(run: impl FnOnce()) {
        let guard = EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
        ]);
        let directory = std::env::temp_dir().join(format!("host-control-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(directory.join(".agent-browser/service")).unwrap();
        guard.set("HOME", directory.to_str().unwrap());
        guard.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        guard.set(
            "AGENT_BROWSER_HOME",
            directory.join(".agent-browser").to_str().unwrap(),
        );
        run();
        // default_sqlite intentionally seals its one-time migration archive.
        // Restore deletion permission only for this disposable fixture's exact
        // archive directories, never a runtime path or a sibling /tmp fixture.
        let service_directory = directory.join(".agent-browser/service");
        for entry in std::fs::read_dir(&service_directory).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let name = name.to_str().unwrap();
            let Some(digest) = name.strip_prefix("migration-archive-") else {
                continue;
            };
            if digest.len() != 16 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                continue;
            }
            let metadata = std::fs::symlink_metadata(entry.path()).unwrap();
            assert!(metadata.is_dir() && !metadata.file_type().is_symlink());
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
                let mode = metadata.permissions().mode() & 0o777;
                assert!(
                    matches!(mode, 0o500 | 0o700),
                    "Unexpected fixture archive mode"
                );
                if mode == 0o500 {
                    std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o700))
                        .unwrap();
                }
            }
            #[cfg(windows)]
            for archived in std::fs::read_dir(entry.path()).unwrap() {
                let archived = archived.unwrap();
                let metadata = std::fs::symlink_metadata(archived.path()).unwrap();
                assert!(metadata.is_file() && !metadata.file_type().is_symlink());
                let mut permissions = metadata.permissions();
                permissions.set_readonly(false);
                std::fs::set_permissions(archived.path(), permissions).unwrap();
            }
        }
        // An asynchronous failure record can land while the tree is removed.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while let Err(error) = std::fs::remove_dir_all(&directory) {
            assert!(
                error.kind() == std::io::ErrorKind::DirectoryNotEmpty
                    && std::time::Instant::now() < until,
                "{error}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    #[test]
    fn known_focus_dispatch_policy_and_control_do_not_read_the_session_document() {
        fixture(|| {
            BrowserSessionSqliteStore::default_sqlite().unwrap();
            let mut command = json!({"action":"view_focus","operatorFocus":true,
                "browserId":"browser:fixture","targetId":"fixture-tab","sessionName":"fixture-task"});
            let before = super::super::browser_session_store::session_snapshot_read_count();
            super::super::browser_host_policy::prepare_dispatch(
                Some("fixture-task"),
                None,
                &mut command,
            )
            .unwrap();
            let result =
                guarded("browser:fixture", &command, || Ok(json!({"success":true}))).unwrap();
            assert_eq!(result["success"], true);
            assert_eq!(
                super::super::browser_session_store::session_snapshot_read_count(),
                before
            );
        });
    }

    #[test]
    fn finished_recorded_actions_leave_no_entry_and_others_still_refuse_a_repeat() {
        fixture(|| {
            let run = |id: &str, recorded: bool, success: bool| {
                let mut admission = admit("browser", "click", id).unwrap().unwrap();
                admission.recorded = recorded;
                admission.finish(success).unwrap();
            };
            run("caller-id", true, true);
            run("unrecorded", false, true);
            run("r1~1~failed", true, false);
            run("r1~1~finished", true, true);
            let control = read("browser").unwrap();
            assert_eq!(
                control.flights.keys().collect::<Vec<_>>(),
                ["r1~1~failed", "unrecorded"]
            );
            assert!(control.owners.keys().eq(control.flights.keys()));
            assert!(admit("browser", "click", "unrecorded").is_err());
            assert!(admit("browser", "click", "r1~1~failed").is_err());
        });
    }

    #[test]
    fn returned_control_requires_successful_current_epoch_page_observation() {
        fixture(|| {
            let location = path("browser").unwrap();
            transaction(&location, |control| {
                control.awaiting_observation = true;
                Ok(())
            })
            .unwrap();
            assert!(admit("browser", "browser_pid", "status").unwrap().is_none());
            assert!(read("browser").unwrap().awaiting_observation);
            admit("browser", "url", "failed-observation")
                .unwrap()
                .unwrap()
                .finish(false)
                .unwrap();
            assert!(check("browser", "click").is_err());
            let stale = admit("browser", "native_capture", "stale-observation")
                .unwrap()
                .unwrap();
            transaction(&location, |control| {
                control.epoch += 1;
                Ok(())
            })
            .unwrap();
            stale.finish(true).unwrap();
            assert!(check("browser", "click").is_err());
            admit("browser", "native_capture", "fresh-observation")
                .unwrap()
                .unwrap()
                .finish(true)
                .unwrap();
            assert!(!read("browser").unwrap().awaiting_observation);
            assert!(check("browser", "click").is_ok());
        });
    }

    #[test]
    fn host_control_rows_preserve_legacy_flights_and_block_after_takeover() {
        fixture(|| {
            let _store = BrowserSessionSqliteStore::default_sqlite().unwrap();
            let location = path("browser").unwrap();
            let mut legacy = Control::default();
            legacy
                .flights
                .insert("lost".into(), "uncertain_no_replay".into());
            let saved = serde_json::to_vec(&legacy).unwrap();
            std::fs::write(&location, &saved).unwrap();
            let dispatch = admit("browser", "click", "live").unwrap().unwrap();
            change("browser", "takeover", 0, "human", "Take control", false).unwrap();
            assert!(admit("browser", "click", "later").is_err());
            dispatch.finish(false).unwrap();
            assert_eq!(
                std::fs::read(&location).unwrap(),
                saved,
                "legacy file was rewritten"
            );
            let current = read("browser").unwrap();
            assert_eq!(current.flights["lost"], "uncertain_no_replay");
            assert_eq!(current.flights["live"], "uncertain_no_replay");
            assert!(current.human);
        });
    }

    #[test]
    fn host_control_atomic_takeover_retains_dispatch_and_requires_fresh_return() {
        fixture(|| {
            let _store = BrowserSessionSqliteStore::default_sqlite().unwrap();
            let flight = admit("browser", "click", "effect").unwrap().unwrap();
            let epoch = change(
                "browser",
                "takeover",
                0,
                "operator",
                "Human assistance",
                false,
            )
            .unwrap();
            assert!(admit("browser", "fill", "after-takeover").is_err());
            assert!(admit("browser", "snapshot", "read").unwrap().is_none());
            assert_eq!(
                read("browser").unwrap().flights["effect"],
                "uncertain_in_flight"
            );
            let epoch = change("browser", "return", epoch, "operator", "Resume", false).unwrap();
            assert!(observed("browser", epoch).is_err());
            assert!(
                reconcile(
                    "browser",
                    "task",
                    epoch,
                    "effect",
                    "operator",
                    "Observed current page"
                )
                .is_err(),
                "Cannot clear a still-live dispatcher"
            );
            flight.finish(true).unwrap();
            assert!(admit("browser", "click", "before-observation").is_err());
            observed("browser", epoch).unwrap();
            let next = admit("browser", "click", "after-observation")
                .unwrap()
                .unwrap();
            next.finish(false).unwrap();
            assert_eq!(
                read("browser").unwrap().flights["after-observation"],
                "uncertain_no_replay"
            );
            assert!(
                admit("browser", "click", "after-observation").is_err(),
                "Never replay an uncertain website effect"
            );
            let next_epoch = change(
                "browser",
                "takeover",
                epoch,
                "operator",
                "Second assistance",
                false,
            )
            .unwrap();
            assert_eq!(
                read("browser").unwrap().flights["effect"],
                "observed_completed"
            );
            let final_epoch = change(
                "browser",
                "return",
                next_epoch,
                "operator",
                "Resume again",
                false,
            )
            .unwrap();
            observed("browser", final_epoch).unwrap();
        });
    }
    #[test]
    fn host_control_restart_preserves_human_capture_pause_and_attributable_override() {
        fixture(|| {
            change("browser", "takeover", 0, "human", "Assist", true).unwrap();
            assert!(check("browser", "screenshot").is_err());
            assert!(check("browser", "status").is_ok());
            assert!(change(
                "browser",
                "override",
                0,
                "operator",
                "Stale override",
                false
            )
            .is_err());
            let epoch = change(
                "browser",
                "override",
                1,
                "operator",
                "Explicit local operator override",
                false,
            )
            .unwrap();
            assert!(check("browser", "click").is_err());
            observed("browser", epoch).unwrap();
            assert!(check("browser", "click").is_ok());
            let state = read("browser").unwrap();
            assert_eq!(state.audit[1]["actor"], "operator");
            assert_eq!(state.audit[1]["operation"], "override");
        });
    }
    #[test]
    fn host_control_concurrent_takeovers_have_one_winner() {
        fixture(|| {
            let _store = BrowserSessionSqliteStore::default_sqlite().unwrap();
            let workers = (0..2)
                .map(|_| {
                    std::thread::spawn(|| {
                        change("browser", "takeover", 0, "operator", "Concurrent", false)
                    })
                })
                .collect::<Vec<_>>();
            let wins = workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .filter(Result::is_ok)
                .count();
            assert_eq!(wins, 1);
        });
    }
    #[test]
    fn host_control_in_flight_effect_and_takeover_run_concurrently() {
        fixture(|| {
            let _store = BrowserSessionSqliteStore::default_sqlite().unwrap();
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (finish_tx, finish_rx) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                let admission = admit("browser", "click", "live-effect").unwrap().unwrap();
                started_tx.send(()).unwrap();
                finish_rx.recv().unwrap();
                admission.finish(true).unwrap();
            });
            started_rx.recv().unwrap();
            let epoch = change(
                "browser",
                "takeover",
                0,
                "human",
                "Concurrent assistance",
                false,
            )
            .unwrap();
            assert!(admit("browser", "fill", "blocked-followup").is_err());
            assert_eq!(
                read("browser").unwrap().flights["live-effect"],
                "uncertain_in_flight"
            );
            let epoch = change(
                "browser",
                "return",
                epoch,
                "human",
                "Explicit return",
                false,
            )
            .unwrap();
            assert!(observed("browser", epoch).is_err());
            finish_tx.send(()).unwrap();
            worker.join().unwrap();
            observed("browser", epoch).unwrap();
            assert_eq!(
                read("browser").unwrap().flights["live-effect"],
                "observed_completed"
            );
        });
    }
    #[test]
    fn host_control_shared_dispatch_rejects_mutation_before_browser_launch() {
        fixture(|| {
            use agent_browser_service_model::{
                BrowserHostTaskBinding, ManagedBrowserInstance, ManagedBrowserSession,
            };
            let mut state = BrowserSessionState::default();
            state.sessions.insert(
                "task".into(),
                ManagedBrowserSession {
                    id: "task".into(),
                    name: "hosted-lane".into(),
                    profile_id: "profile".into(),
                    browser_id: "browser".into(),
                    created_at_ms: 1,
                    last_activity_at_ms: 1,
                    expires_at_ms: u64::MAX,
                    current_tab_id: None,
                },
            );
            state.browsers.insert(
                "browser".into(),
                ManagedBrowserInstance {
                    id: "browser".into(),
                    profile_id: "profile".into(),
                    pid: 999999,
                    cdp_endpoint: "ws://127.0.0.1:1".into(),
                    desktop: None,
                    active_session_ids: vec!["task".into()],
                },
            );
            let binding:BrowserHostTaskBinding=serde_json::from_value(json!({"request":{"version":1,"hostId":"app","participantId":"participant","sessionId":"session","placement":{"mode":"required","desktop":{"desktopId":"desktop","generation":1}}},"desktop":{"desktop_id":"desktop","friendly_route_label":"Desktop 1","generation":1}})).unwrap();
            state.host_bindings.insert("task".into(), binding);
            BrowserSessionSqliteStore::default_sqlite()
                .unwrap()
                .save_session_state(&state)
                .unwrap();
            change("browser", "takeover", 0, "human", "Assist", true).unwrap();
            // MCP, CLI and service requests meet this shared native dispatcher.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let mut daemon = super::super::action_runtime::runtime::DaemonState::new();
            daemon.session_name = Some("hosted-lane".into());
            for action in ["click", "evaluate", "desktop_interact", "screenshot"] {
                let response = runtime.block_on(super::super::actions::execute_command(
                    &json!({"id":format!("blocked-{action}"),"action":action}),
                    &mut daemon,
                ));
                assert_eq!(response["success"], false, "{action}");
                assert!(
                    response["error"]
                        .as_str()
                        .unwrap()
                        .starts_with("browser_control_"),
                    "{response}"
                );
                assert!(daemon.browser.is_none());
            }
            // Exercise the canonical public Service request body normalization
            // shared by HTTP /api/service/request and service MCP ingress, then
            // its actual native action dispatcher. This does not claim an HTTP
            // socket/authentication acceptance result.
            let service_request = json!({"action":"click","sessionName":"hosted-lane","serviceName":"fixture-service","agentName":"control-acceptance","taskName":"Reject automation during human assistance","params":{"selector":"#synthetic-control"}});
            let normalized = crate::native::service_request::normalize_service_request(
                crate::native::service_request::ServiceRequestNormalization {
                    request: &service_request,
                    service_state: None,
                    authenticated_principal: None,
                    fallback_principal: None,
                    request_id: "service-control-rejection",
                    effective_session: Some("hosted-lane"),
                },
            )
            .unwrap();
            assert_eq!(normalized.command["action"], "click");
            let service_response = runtime.block_on(super::super::actions::execute_command(
                &normalized.command,
                &mut daemon,
            ));
            assert_eq!(service_response["success"], false);
            assert!(
                service_response["error"]
                    .as_str()
                    .unwrap()
                    .starts_with("browser_control_human"),
                "{service_response}"
            );
            assert!(
                daemon.browser.is_none(),
                "Service refusal must precede launch or browser input"
            );
            assert!(check_state(
                &state,
                "hosted-lane",
                &json!({"action":"browser_session_attach"})
            )
            .is_err());
            assert!(check_state(
                &state,
                "",
                &json!({"action":"browser_session_close","sessionId":"task"})
            )
            .is_err());
            assert!(check_state(&state, "foreign-lane", &json!({"action":"click"})).is_ok());
        });
    }
    #[cfg(unix)]
    include!("browser_host_return_tests.rs");
}
