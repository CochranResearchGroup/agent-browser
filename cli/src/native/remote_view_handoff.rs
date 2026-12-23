use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::remote_view::{
    readiness_state, route_binding_readiness, RemoteViewAcquisitionPlan, RemoteViewOpenIntent,
    RemoteViewRouteBinding,
};
use super::remote_view_finalization::finalize_route_bound_acquisition;
use super::remote_view_lease::{RouteBoundLeaseLifecycle, RouteBoundLeaseState};
use super::remote_view_proof::{
    remote_view_operator_visible_state, remote_view_target_component_state,
};
use super::service_model::{
    BrowserHealth, ControlInputProvider, DisplayAllocation, DurableHandoffPresentationReceipt,
    RemoteViewAcquisitionLease, RemoteViewHandoff, RemoteViewRoute, RoutePoolEntry, ServiceState,
    TabLifecycle, ViewStreamProvider,
};
use super::service_retained_state::reconcile_matching_inactive_terminal_route_quarantines;
use super::service_store::{
    JsonServiceStateStore, LockedServiceStateRepository, ServiceStateRepository,
};
use crate::process_identity::RecordedProcessIdentity;
use crate::runtime_owner_transfer::{ProfileOwner, ProfileOwnerState};

pub struct RouteBoundHandoffPlannedResponseInput<'a> {
    pub intent: &'a RemoteViewOpenIntent,
    pub route_binding: &'a RemoteViewRouteBinding,
    pub acquisition_plan: &'a RemoteViewAcquisitionPlan,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub managed_one_time_profile: &'a Value,
    pub one_time_profile_warning: &'a Value,
    pub operator_visible: &'a Value,
    pub launch_command: &'a Value,
    pub tab_command: &'a Value,
    pub checkout_command: &'a Value,
}

pub struct RouteBoundHandoffOpenedResponseInput<'a> {
    pub handoff_id: Option<&'a str>,
    pub handoff_url: Option<&'a str>,
    pub intent: &'a RemoteViewOpenIntent,
    pub planned_route_binding: &'a RemoteViewRouteBinding,
    pub final_route_binding: &'a RemoteViewRouteBinding,
    pub acquisition_plan: &'a RemoteViewAcquisitionPlan,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub managed_one_time_profile: &'a Value,
    pub one_time_profile_warning: &'a Value,
    pub final_operator_visible: &'a Value,
    pub pre_checkout_operator_visible: &'a Value,
    pub browser_build_proof: &'a Value,
    pub launch: &'a Value,
    pub tab: &'a Value,
    pub focus: &'a Value,
    pub checkout: &'a Value,
    pub acquisition_lease: &'a Value,
    pub display_access_grant: &'a Value,
    pub reused_current_browser: bool,
    pub visible_window_proof: &'a Value,
}

pub struct CompleteRouteBoundHandoffOpenInput<'a> {
    pub handoff_id: Option<&'a str>,
    pub retained_handoff: Option<&'a RemoteViewHandoff>,
    pub retained_owner: Option<&'a ProfileOwner>,
    pub intent: &'a RemoteViewOpenIntent,
    pub planned_route_binding: &'a RemoteViewRouteBinding,
    pub acquisition_plan: &'a RemoteViewAcquisitionPlan,
    pub repository: &'a LockedServiceStateRepository<JsonServiceStateStore>,
    pub lease: &'a RemoteViewAcquisitionLease,
    pub observed_at: &'a str,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub managed_one_time_profile: &'a Value,
    pub one_time_profile_warning: &'a Value,
    pub final_operator_visible: &'a Value,
    pub pre_checkout_operator_visible: &'a Value,
    pub launch_command: &'a Value,
    pub launch: &'a Value,
    pub tab: &'a Value,
    pub focus: &'a Value,
    pub checkout: &'a Value,
    pub display_access_grant: &'a Value,
    pub reused_current_browser: bool,
    pub visible_window_proof: &'a Value,
    pub dashboard_deployment_generation: Option<&'a str>,
}

pub struct RouteBoundHandoffRecordInput<'a> {
    pub state: &'a str,
    pub intent: &'a RemoteViewOpenIntent,
    pub route_binding: &'a RemoteViewRouteBinding,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub operator_visible: &'a Value,
    pub tab: Option<&'a Value>,
    pub browser_build_proof: Option<&'a Value>,
}

pub struct RouteBoundHandoffSharedAcquisitionInput<'a> {
    pub state: &'a str,
    pub intent: &'a RemoteViewOpenIntent,
    pub route_binding: &'a RemoteViewRouteBinding,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub tab: Option<&'a Value>,
    pub reused_current_browser: bool,
}

pub struct SharedProfileAcquisitionResultInput<'a> {
    pub state: Option<&'a str>,
    pub mode: &'a str,
    pub action: &'a str,
    pub recommended_action: Option<&'a str>,
    pub browser_reused: bool,
    pub tab_opened: bool,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub profile_id: Option<&'a Value>,
    pub requested_profile: Option<&'a str>,
    pub planned_profile: Option<&'a str>,
    pub requested_browser_id: Option<&'a str>,
    pub requested_session_name: Option<&'a str>,
    pub route_hint_source: &'a str,
    pub route_hint_fields: &'a [&'a str],
    pub route_bound: bool,
    pub route_id: Option<&'a str>,
    pub display_allocation_id: Option<&'a str>,
    pub route_pool_entry_id: Option<&'a str>,
    pub provider: Option<Value>,
    pub provider_mode: Option<&'a str>,
    pub tab_acquisition_decision: Option<&'a str>,
}

pub struct BeginRouteBoundHandoffAcquisitionInput<'a> {
    pub inline_route_pool_entry: Option<&'a RoutePoolEntry>,
    pub acquisition_plan: &'a RemoteViewAcquisitionPlan,
    pub browser_id: &'a str,
    pub session_id: &'a str,
    pub observed_at: &'a str,
    pub default_control_input: Option<ControlInputProvider>,
}

pub struct RouteBoundHandoffFailureRollbackInput<'a> {
    pub lease: &'a RemoteViewAcquisitionLease,
    pub phase: &'a str,
    pub error: &'a str,
    pub cleanup: &'a Value,
    pub observed_at: &'a str,
}

pub struct RouteBoundHandoffFailureCleanupInput<'a> {
    pub lease_id: &'a str,
    pub rollback: &'a Value,
    pub cleanup: &'a Value,
    pub observed_at: &'a str,
}

pub struct RouteBoundHandoffFailureRecoveryInput<'a> {
    pub lease: &'a RemoteViewAcquisitionLease,
    pub phase: &'a str,
    pub error: &'a str,
    pub rollback_cleanup: &'a Value,
    pub launch: &'a Value,
    pub tab: Option<&'a Value>,
    pub observed_at: &'a str,
}

pub struct RouteBoundHandoffFailureRecovery {
    pub rollback: Value,
    pub cleanup_plan: RouteBoundHandoffFailureCleanupPlan,
    pub cleanup_task: RouteBoundHandoffFailureCleanupTask,
    pub skipped_cleanup: Option<Value>,
}

pub struct RouteBoundHandoffImmediateFailureInput<'a> {
    pub lease: &'a RemoteViewAcquisitionLease,
    pub phase: &'a str,
    pub error: &'a str,
    pub cleanup: &'a Value,
    pub observed_at: &'a str,
}

pub struct RouteBoundHandoffImmediateFailure {
    pub rollback: Value,
    pub summary: String,
}

pub struct RouteBoundHandoffFailureCleanupSummary {
    pub rollback: Value,
    pub summary: String,
}

pub struct RouteBoundHandoffProofFailure {
    pub error: String,
    pub cleanup: Value,
}

pub struct RouteBoundHandoffPostCheckoutProof {
    pub final_route_binding: RemoteViewRouteBinding,
    pub final_operator_visible: Value,
    pub failure: Option<RouteBoundHandoffProofFailure>,
}

pub struct RouteBoundHandoffRollbackFailure {
    pub phase: &'static str,
    pub cleanup: Value,
}

pub struct RouteBoundHandoffPostCheckoutProofInput<'a> {
    pub planned_route_binding: &'a RemoteViewRouteBinding,
    pub checkout: &'a Value,
    pub browser_id: &'a str,
    pub session_name: &'a str,
    pub pre_checkout_operator_visible: &'a Value,
    pub tab: Option<&'a Value>,
    pub expected_url: Option<&'a str>,
}

pub struct RouteBoundHandoffPlan {
    pub route_binding: RemoteViewRouteBinding,
    pub launch_command: Value,
    pub tab_command: Value,
    pub checkout_command: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteBoundHandoffFailureCleanupPlan {
    CloseOpenedTab { index: u64 },
    CloseNewBrowser,
    SkipExistingBrowserReused { reason: &'static str },
}

#[derive(Debug, Clone, PartialEq)]
pub enum RouteBoundHandoffFailureCleanupTask {
    CloseOpenedTab { index: u64, command: Value },
    CloseNewBrowser { command: Value },
    Skipped { cleanup: Value },
}

pub fn route_bound_handoff_plan(
    cmd: &Value,
    acquisition_plan: &RemoteViewAcquisitionPlan,
    browser_id: &str,
    session_id: &str,
) -> RouteBoundHandoffPlan {
    let route_binding =
        normalize_route_bound_handoff_route_binding(acquisition_plan.route_binding.clone());
    let launch_command = route_bound_handoff_launch_command(cmd, &route_binding);
    let tab_command = route_bound_handoff_tab_command(cmd, browser_id, session_id);
    let checkout_command =
        route_bound_handoff_checkout_command(cmd, &route_binding, browser_id, session_id);

    RouteBoundHandoffPlan {
        route_binding,
        launch_command,
        tab_command,
        checkout_command,
    }
}

pub fn route_bound_handoff_operator_visible(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    visible_window_proof: Option<&Value>,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> Value {
    let proof_state = visible_window_proof
        .and_then(|proof| proof.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("not_checked");
    let target_id = tab
        .and_then(|tab| tab.get("targetId"))
        .and_then(Value::as_str);
    let target_url = tab.and_then(|tab| tab.get("url")).and_then(Value::as_str);
    let target_title = tab.and_then(|tab| tab.get("title")).and_then(Value::as_str);
    let profile_id = tab
        .and_then(|tab| tab.get("profileId").or_else(|| tab.get("runtimeProfile")))
        .and_then(Value::as_str);
    let url_readiness = route_bound_handoff_target_url_readiness(expected_url, target_url);
    let route_state = route_bound_handoff_route_state(route_binding);
    let route_readiness_state = route_binding
        .readiness
        .as_ref()
        .and_then(readiness_state)
        .filter(|state| !state.trim().is_empty());
    let route_reason = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("reason").or_else(|| readiness.get("message")))
        .and_then(Value::as_str);
    let target_state = remote_view_target_component_state(tab.is_some(), target_id, url_readiness);
    let guacamole_state = route_bound_handoff_guacamole_state(route_binding);
    let guacamole_readiness_state = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("state"))
        .and_then(Value::as_str);
    let guacamole_reason = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("reason").or_else(|| readiness.get("message")))
        .and_then(Value::as_str);
    let guacamole_has_route =
        route_binding.frame_url.is_some() || route_binding.external_url.is_some();
    let operator_access = route_bound_handoff_operator_access(route_binding);
    let operator_access_state = operator_access
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("not_checked");
    let operator_state = remote_view_operator_visible_state(
        route_state,
        proof_state,
        target_state,
        guacamole_state,
        operator_access_state,
    );

    json!({
        "state": operator_state,
        "browserId": browser_id,
        "sessionName": session_name,
        "routeId": route_binding.route_id,
        "routePoolEntryId": route_binding.route_pool_entry_id,
        "displayAllocationId": route_binding.display_allocation_id,
        "displayName": route_binding.launch_display_name,
        "displayIsolation": route_binding.display_isolation,
        "provider": route_binding.provider,
        "providerMode": route_binding.provider_mode,
        "proof": visible_window_proof.cloned(),
        "target": {
            "state": target_state,
            "targetId": target_id,
            "url": target_url,
            "expectedUrl": expected_url,
            "title": target_title,
            "profileId": profile_id,
            "urlReadiness": url_readiness,
        },
        "components": {
            "route": {
                "state": route_state,
                "routeId": route_binding.route_id,
                "routePoolEntryId": route_binding.route_pool_entry_id,
                "routePoolEntryState": route_binding.route_pool_entry_state,
                "currentRouteAllocationId": route_binding.current_route_allocation_id,
                "readinessState": route_readiness_state,
                "reason": route_reason,
                "readiness": route_binding.readiness.clone(),
            },
            "display": {
                "state": proof_state,
                "displayAllocationId": route_binding.display_allocation_id,
                "displayName": route_binding.launch_display_name,
                "displayIsolation": route_binding.display_isolation,
                "contentState": visible_window_proof
                    .and_then(|proof| proof.pointer("/displayContent/state"))
                    .and_then(Value::as_str),
            },
            "browser": {
                "state": "ready",
                "browserId": browser_id,
                "sessionName": session_name,
                "profileId": profile_id,
            },
            "tab": {
                "state": target_state,
                "targetId": target_id,
                "url": target_url,
                "expectedUrl": expected_url,
                "urlReadiness": url_readiness,
                "title": target_title,
                "targetReadiness": tab
                    .and_then(|tab| tab.get("targetReadiness"))
                    .cloned(),
                "urlReadbackAttempts": tab
                    .and_then(|tab| tab.get("urlReadbackAttempts"))
                    .cloned(),
                "targetSwitch": tab
                    .and_then(|tab| tab.get("targetSwitch"))
                    .cloned(),
                "targetNavigation": tab
                    .and_then(|tab| tab.get("targetNavigation"))
                    .cloned(),
                "targetReselection": tab
                    .and_then(|tab| tab.get("targetReselection"))
                    .cloned(),
                "tabAcquisitionDecision": tab
                    .and_then(|tab| tab.get("tabAcquisitionDecision"))
                    .cloned(),
            },
            "stream": {
                "state": proof_state,
                "provider": route_binding.provider,
                "providerMode": route_binding.provider_mode,
            },
            "guacamole": {
                "state": guacamole_state,
                "readinessState": guacamole_readiness_state,
                "reason": guacamole_reason,
                "hasRouteUrl": guacamole_has_route,
                "frameUrl": route_binding.frame_url,
                "externalUrl": route_binding.external_url,
                "connectionId": route_binding.connection_id,
                "connectionName": route_binding.connection_name,
                "readiness": route_binding.readiness.clone(),
            },
            "operatorAccess": operator_access
        },
    })
}

/// Build operator-visible evidence for a CDP-free manual-seeding browser.
/// The process-bound window replaces the CDP target component; this function
/// deliberately emits no authentication claim.
pub fn route_bound_manual_seeding_operator_visible(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    browser_pid: Option<u32>,
    visible_window_proof: Option<&Value>,
) -> Value {
    let mut result = route_bound_handoff_operator_visible(
        route_binding,
        browser_id,
        session_name,
        visible_window_proof,
        None,
        None,
    );
    let proof_state = visible_window_proof
        .and_then(|proof| proof.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("not_checked");
    let process_state = if browser_pid.is_some() && proof_state == "ready" {
        "ready"
    } else {
        "not_ready"
    };
    let route_state = route_bound_handoff_route_state(route_binding);
    let guacamole_state = route_bound_handoff_guacamole_state(route_binding);
    let operator_access_state = route_bound_handoff_operator_access(route_binding)
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("not_checked")
        .to_string();
    let operator_state = remote_view_operator_visible_state(
        route_state,
        proof_state,
        process_state,
        guacamole_state,
        &operator_access_state,
    );
    result["state"] = Value::String(operator_state.clone());
    result["target"] = json!({
        "state": "not_applicable",
        "reason": "manual_seeding_has_no_cdp_target",
    });
    result["manualSeedingProcess"] = json!({
        "state": process_state,
        "pid": browser_pid,
        "identitySource": "process_bound_visible_window_proof",
    });
    result["authentication"] = json!({
        "state": "not_probed",
        "reason": "visibility_is_not_authentication_evidence",
    });
    if operator_state != "ready" {
        let code = if browser_pid.is_none() {
            "process_identity_unproven"
        } else if proof_state != "ready" {
            proof_state
        } else if route_binding.route_id.trim().is_empty()
            || route_binding
                .route_pool_entry_state
                .as_deref()
                .is_some_and(|state| !matches!(state, "available" | "checked_out"))
        {
            "stale_or_unready_route"
        } else if guacamole_state != "ready" {
            "guacamole_unavailable"
        } else if route_state != "ready" {
            "stale_or_unready_route"
        } else if operator_access_state != "ready" {
            "public_operator_unavailable"
        } else {
            "operator_visibility_unproven"
        };
        result["notVisible"] = json!({
            "code": code,
            "state": operator_state,
            "processState": process_state,
            "proofState": proof_state,
            "routeState": route_state,
            "guacamoleState": guacamole_state,
            "operatorAccessState": operator_access_state,
        });
    }
    result
}

fn route_bound_handoff_operator_access(route_binding: &RemoteViewRouteBinding) -> Value {
    let public_url = route_descriptor_url(route_binding, "publicOperatorUrl");
    let dashboard_url = route_descriptor_url(route_binding, "dashboardEmbedUrl");
    let requires_check = public_url.is_some() || dashboard_url.is_some();
    let readiness = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("operatorAccess"));
    let readiness_state = readiness
        .and_then(readiness_state)
        .filter(|state| !state.trim().is_empty());
    let reason = readiness
        .and_then(|readiness| readiness.get("reason").or_else(|| readiness.get("message")))
        .and_then(Value::as_str);
    let http_status = readiness
        .and_then(|readiness| {
            readiness
                .get("httpStatus")
                .or_else(|| readiness.get("statusCode"))
        })
        .and_then(Value::as_u64);
    let state = match readiness_state.as_deref() {
        Some("ready") => "ready",
        Some("not_required") => "ready",
        Some("public_operator_unavailable")
        | Some("auth_expired")
        | Some("dashboard_unavailable")
        | Some("proxy_failed")
        | Some("timed_out")
        | Some("invalid_payload") => "public_operator_unavailable",
        Some("not_checked") => "public_operator_not_checked",
        Some(_) => "public_operator_unavailable",
        None if requires_check => "public_operator_not_checked",
        None => "ready",
    };
    json!({
        "state": state,
        "required": requires_check,
        "publicOperatorUrl": public_url,
        "dashboardEmbedUrl": dashboard_url,
        "readinessState": readiness_state,
        "reason": reason,
        "httpStatus": http_status,
    })
}

fn route_descriptor_url(route_binding: &RemoteViewRouteBinding, key: &str) -> Option<String> {
    route_binding
        .route_descriptor
        .as_ref()
        .and_then(|descriptor| descriptor.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

/// Derive an authenticated dashboard handoff URL without exposing the
/// provider's ephemeral route, connection, or browser target identifiers.
pub fn durable_remote_view_handoff_url(
    route_binding: &RemoteViewRouteBinding,
    handoff_id: &str,
) -> Option<String> {
    let handoff_id = handoff_id.trim();
    if handoff_id.is_empty() {
        return None;
    }

    // A durable handoff is served by the authenticated dashboard ingress. A
    // provider external URL may point directly at Guacamole and must never be
    // rewritten into a dashboard-only `/remote-view/<id>` path.
    let public_url = route_descriptor_url(route_binding, "publicOperatorUrl")?;
    let mut url = url::Url::parse(&public_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }

    url.set_path("/");
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .push("remote-view")
        .push(handoff_id);
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// Rebuild a `remote_view_open` request from durable intent while discarding
/// route and display selectors that are expected to expire between opens. The
/// recorded URL remains a non-mutating selector for reacquiring a live target
/// when its historical CDP target ID expired.
pub fn remote_view_handoff_resolution_command(
    handoff: &RemoteViewHandoff,
    service_job_id: &str,
    allow_reopen_closed: bool,
) -> Result<Value, String> {
    let mut command = handoff
        .intent
        .as_object()
        .cloned()
        .ok_or_else(|| "remote_view_handoff_intent_must_be_an_object".to_string())?;
    for key in [
        "url",
        "routePoolEntryId",
        "routeId",
        "displayAllocationId",
        "remoteHeadedDisplay",
    ] {
        command.remove(key);
    }
    command.insert(
        "action".to_string(),
        Value::String("remote_view_open".to_string()),
    );
    command.insert(
        "remoteViewHandoffId".to_string(),
        Value::String(handoff.id.clone()),
    );
    command.insert(
        "serviceJobId".to_string(),
        Value::String(service_job_id.to_string()),
    );
    if let Some(browser_id) = handoff.browser_id.as_ref() {
        command.insert("browserId".to_string(), Value::String(browser_id.clone()));
    }
    if let Some(session_name) = handoff.session_name.as_ref() {
        command.insert(
            "sessionName".to_string(),
            Value::String(session_name.clone()),
        );
    }
    if !allow_reopen_closed {
        command.insert(
            "durableResolutionMode".to_string(),
            Value::String("reacquire_only".to_string()),
        );
        if let Some(desired_url) = handoff
            .desired_url
            .as_deref()
            .or_else(|| handoff.intent.get("url").and_then(Value::as_str))
        {
            command.insert("url".to_string(), Value::String(desired_url.to_string()));
        }
        if let Some(target_id) = handoff.target_id.as_ref() {
            command.insert(
                "preferredTargetId".to_string(),
                Value::String(target_id.clone()),
            );
        }
    } else if let Some(desired_url) = handoff.desired_url.as_ref() {
        command.insert(
            "durableResolutionMode".to_string(),
            Value::String("explicit_reopen".to_string()),
        );
        command.insert("url".to_string(), Value::String(desired_url.clone()));
    }
    Ok(Value::Object(command))
}

/// Resolve a durable handoff's effect lane through the unique ready owner of
/// the same logical browser process. Owner generations may advance across a
/// transactional runtime transfer, while the retained process identity must
/// remain unchanged.
pub(crate) fn remote_view_handoff_ready_owner_session(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
) -> Option<String> {
    let browser_id = handoff.browser_id.as_deref()?;
    let target_id = handoff.target_id.as_deref()?;
    let browser = state.browsers.get(browser_id)?;
    let process = state.browser_process_identities.get(browser_id)?;
    if browser.id != browser_id
        || browser.health != BrowserHealth::Ready
        || browser.pid != Some(process.process_identity.pid)
    {
        return None;
    }
    let process_instance_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&process.process_identity).ok()?)
    );

    unique_ready_handoff_owner_session(
        state,
        browser_id,
        &process_instance_digest,
        |owner_session| {
            browser.tab_handles.iter().any(|tab| {
                tab.valid
                    && tab.browser_id == browser_id
                    && tab.target_id.as_deref() == Some(target_id)
                    && tab.session_name.as_deref() == Some(owner_session)
            })
        },
    )
}

/// Join a browser record and process birth to a unique ready owner.
pub(crate) fn current_handoff_process_owner<'a>(
    state: &'a ServiceState,
    browser_id: &str,
    session_name: &str,
) -> Option<(&'a ProfileOwner, &'a RecordedProcessIdentity)> {
    let browser = state.browsers.get(browser_id)?;
    let process = &state
        .browser_process_identities
        .get(browser_id)?
        .process_identity;
    if browser.id != browser_id
        || browser.health != BrowserHealth::Ready
        || browser.pid != Some(process.pid)
    {
        return None;
    }
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(process).ok()?));
    let mut owners = state
        .runtime_owner_registry
        .owners()
        .values()
        .filter(|owner| {
            owner.state == ProfileOwnerState::Ready
                && owner.pending_transfer.is_none()
                && runtime_owner_matches_browser_or_legacy_route_alias(state, owner, browser_id)
                && owner.process_instance_digest == digest
                && browser
                    .active_session_ids
                    .contains(&owner.daemon_session_route)
        });
    let owner = owners.next()?;
    (owners.next().is_none() && owner.daemon_session_route == session_name)
        .then_some((owner, process))
}

pub(crate) fn require_current_handoff(
    state: &ServiceState,
    expected: &RemoteViewHandoff,
) -> Result<(), String> {
    match state.remote_view_handoffs.get(&expected.id) {
        None => Err("durable_handoff_deleted: retained handoff is no longer registered".into()),
        Some(current) if current != expected => {
            Err("durable_handoff_changed: retained handoff changed during resolution".into())
        }
        Some(_) => Ok(()),
    }
}

/// Check the committed route and display bound by a presentation receipt.
pub(crate) fn current_handoff_presentation_route_matches(
    state: &ServiceState,
    receipt: &DurableHandoffPresentationReceipt,
    session_name: Option<&str>,
) -> bool {
    let browser_id = Some(receipt.logical_browser_id.as_str());
    state
        .remote_view_routes
        .get(&receipt.route_id)
        .is_some_and(|route| {
            route.state == "ready"
                && route.browser_id.as_deref() == browser_id
                && route.session_id.as_deref() == session_name
                && route.provider == receipt.observed_stream_provider
                && route.display_allocation_id.as_deref()
                    == Some(receipt.display_allocation_id.as_str())
        })
        && state
            .display_allocations
            .get(&receipt.display_allocation_id)
            .is_some_and(|display| {
                display.state == "ready"
                    && display.owner_browser_id.as_deref() == browser_id
                    && display.owner_session_id.as_deref() == session_name
            })
}

/// Return whether an exact runtime owner controls the physical browser row.
///
/// After an adopted browser crosses a runtime handoff, the owner registry can
/// use the handoff session as its logical browser id while Service State keeps
/// the retained process under its physical browser id. The active owner
/// session is the authoritative alias edge between those identities.
pub(crate) fn runtime_owner_controls_browser(
    state: &ServiceState,
    owner: &ProfileOwner,
    browser_id: &str,
) -> bool {
    owner.browser_id == browser_id
        || state
            .sessions
            .get(&owner.daemon_session_route)
            .is_some_and(|session| {
                !matches!(
                    session.lease,
                    super::service_model::LeaseState::Released
                        | super::service_model::LeaseState::Expired
                ) && session.browser_ids.iter().any(|id| id == browser_id)
            })
}

/// Resolve the still-effect-capable source owner of an exact pre-commit
/// transfer so workstation bootstrap can stage the candidate that will first
/// abort the descriptor-backed transfer and retry it.
pub(crate) fn remote_view_handoff_recoverable_pending_owner_session(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
) -> Option<String> {
    let browser_id = handoff.browser_id.as_deref()?;
    let target_id = handoff.target_id.as_deref()?;
    let browser = state.browsers.get(browser_id)?;
    let process = state.browser_process_identities.get(browser_id)?;
    if browser.id != browser_id
        || browser.health != BrowserHealth::Ready
        || browser.pid != Some(process.process_identity.pid)
    {
        return None;
    }
    let process_instance_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&process.process_identity).ok()?)
    );
    let mut owners = state
        .runtime_owner_registry
        .owners()
        .values()
        .filter(|owner| {
            let pending = owner.pending_transfer.as_ref();
            owner.state == ProfileOwnerState::Ready
                && runtime_owner_controls_browser(state, owner, browser_id)
                && owner.process_instance_digest == process_instance_digest
                && !owner.daemon_session_route.trim().is_empty()
                && pending.is_some_and(|proposal| {
                    !proposal.candidate_effect_capable
                        && proposal.previous_owner_generation == owner.owner_generation
                        && proposal.request.expected_owner_generation == owner.owner_generation
                        && proposal.request.expected_owner_id.as_deref()
                            == Some(owner.owner_id.as_str())
                        && proposal.request.profile_identity_digest == owner.profile_identity_digest
                        && proposal.request.logical_browser_id == owner.browser_id
                        && proposal.request.process_instance_digest == owner.process_instance_digest
                })
                && browser
                    .active_session_ids
                    .iter()
                    .any(|session_id| session_id == &owner.daemon_session_route)
                && browser.tab_handles.iter().any(|tab| {
                    tab.valid
                        && tab.browser_id == browser_id
                        && tab.target_id.as_deref() == Some(target_id)
                        && tab.session_name.as_deref() == Some(owner.daemon_session_route.as_str())
                })
        });
    let owner = owners.next()?;
    if owners.next().is_some() {
        return None;
    }
    Some(owner.daemon_session_route.clone())
}

/// Resolve a retained handoff from fresh read-only process and CDP evidence.
///
/// Persisted browser health and tab projections can lag a live runtime after a
/// failed upgrade rolls ownership back. This observer keeps the exact recorded
/// process identity and runtime-owner checks, restricts CDP probing to loopback,
/// and requires the handoff's exact target to still be live. It never writes
/// Service State or launches a browser.
pub(crate) fn remote_view_handoff_live_owner_session(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
) -> Option<String> {
    let browser_id = handoff.browser_id.as_deref()?;
    let target_id = handoff.target_id.as_deref()?;
    let browser = state.browsers.get(browser_id)?;
    let process = state.browser_process_identities.get(browser_id)?;
    if browser.id != browser_id || browser.pid != Some(process.process_identity.pid) {
        return None;
    }
    let observation = crate::process_identity::observe_process(process.process_identity.pid);
    let assessment = crate::process_identity::assess_process_ownership(
        Some(&process.process_identity),
        observation,
        crate::process_identity::LegacyProfileProof::Unproven,
    );
    if assessment.ownership != crate::process_identity::RuntimeProcessOwnership::MatchingBrowser {
        return None;
    }
    let endpoint = url::Url::parse(browser.cdp_endpoint.as_deref()?).ok()?;
    let loopback = endpoint.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
    });
    if !loopback {
        return None;
    }
    let targets = crate::runtime_profile::fetch_runtime_targets(endpoint.port()?).ok()?;
    if !targets.iter().any(|target| {
        target.id == target_id && matches!(target.target_type.as_str(), "page" | "webview")
    }) {
        return None;
    }
    let process_instance_digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&process.process_identity).ok()?)
    );
    unique_ready_handoff_owner_session(state, browser_id, &process_instance_digest, |_| true)
}

fn unique_ready_handoff_owner_session(
    state: &ServiceState,
    browser_id: &str,
    process_instance_digest: &str,
    target_is_bound: impl Fn(&str) -> bool,
) -> Option<String> {
    let browser = state.browsers.get(browser_id)?;
    let mut owners = state
        .runtime_owner_registry
        .owners()
        .values()
        .filter(|owner| {
            owner.state == ProfileOwnerState::Ready
                && owner.pending_transfer.is_none()
                && runtime_owner_matches_browser_or_legacy_route_alias(state, owner, browser_id)
                && owner.process_instance_digest == process_instance_digest
                && !owner.daemon_session_route.trim().is_empty()
                && browser
                    .active_session_ids
                    .iter()
                    .any(|session_id| session_id == &owner.daemon_session_route)
                && target_is_bound(owner.daemon_session_route.as_str())
        });
    let owner = owners.next()?;
    if owners.next().is_some() {
        return None;
    }
    Some(owner.daemon_session_route.clone())
}

/// Accept the stable browser identity or one legacy owner record that copied
/// its daemon route into `browserId`. The legacy form is admissible only when
/// that synthetic browser does not exist and the stable browser is actively
/// bound to the same daemon route. Callers must also prove process identity.
pub(crate) fn runtime_owner_matches_browser_or_legacy_route_alias(
    state: &ServiceState,
    owner: &crate::runtime_owner_transfer::ProfileOwner,
    browser_id: &str,
) -> bool {
    if owner.browser_id == browser_id {
        return true;
    }
    if state.browsers.contains_key(&owner.browser_id) {
        return false;
    }
    if owner.browser_id == format!("session:{}", owner.daemon_session_route)
        && state.browsers.get(browser_id).is_some_and(|browser| {
            browser
                .active_session_ids
                .iter()
                .any(|session_id| session_id == &owner.daemon_session_route)
        })
    {
        return true;
    }
    crate::runtime_adoption::canonical_exact_owner_browser_id(state, owner).as_deref()
        == Some(browser_id)
}

/// Reapply a retained remote-view route only when current service state proves
/// that the handoff's browser and session still own its ready display and
/// checked-out route. Invalid or stale retained selectors remain discarded so
/// the caller can make a best-effort fresh acquisition.
pub fn apply_retained_remote_view_route(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
    command: &mut Value,
) -> bool {
    if command.get("action").and_then(Value::as_str) != Some("remote_view_open") {
        return false;
    }

    let (
        Some(browser_id),
        Some(session_name),
        Some(route_id),
        Some(route_pool_entry_id),
        Some(display_allocation_id),
    ) = (
        handoff.browser_id.as_deref(),
        handoff.session_name.as_deref(),
        handoff.last_route_id.as_deref(),
        handoff.last_route_pool_entry_id.as_deref(),
        handoff.last_display_allocation_id.as_deref(),
    )
    else {
        return false;
    };

    let Some(route) = state.remote_view_routes.get(route_id) else {
        return false;
    };
    if route.id != route_id
        || !matches!(route.state.as_str(), "ready" | "pending" | "checked_out")
        || route.browser_id.as_deref() != Some(browser_id)
        || route.session_id.as_deref() != Some(session_name)
        || route.display_allocation_id.as_deref() != Some(display_allocation_id)
        || handoff
            .view_stream_provider
            .as_ref()
            .is_some_and(|provider| provider != &route.provider)
    {
        return false;
    }

    let Some(route_pool_entry) = state.route_pool.get(route_pool_entry_id) else {
        return false;
    };
    if route_pool_entry.id != route_pool_entry_id
        || !matches!(route_pool_entry.state.as_str(), "checked_out" | "pending")
        || route_pool_entry.route_id != route_id
        || route_pool_entry.current_route_allocation_id.as_deref() != Some(route_id)
        || route_pool_entry.provider != route.provider
    {
        return false;
    }

    let Some(display_allocation) = state.display_allocations.get(display_allocation_id) else {
        return false;
    };
    if display_allocation.id != display_allocation_id
        || display_allocation.state != "ready"
        || display_allocation.owner_browser_id.as_deref() != Some(browser_id)
        || display_allocation.owner_session_id.as_deref() != Some(session_name)
        || !display_allocation
            .route_ids
            .iter()
            .any(|candidate| candidate == route_id)
    {
        return false;
    }

    let Some(command) = command.as_object_mut() else {
        return false;
    };
    command.insert(
        "routePoolEntryId".to_string(),
        Value::String(route_pool_entry_id.to_string()),
    );
    command.insert("routeId".to_string(), Value::String(route_id.to_string()));
    command.insert(
        "displayAllocationId".to_string(),
        Value::String(display_allocation_id.to_string()),
    );
    true
}

/// Prefer a retained route for an already-live browser even when rollback has
/// returned the route-pool entry to `available`. The caller must first prove
/// that the exact retained browser/session is live. This helper remains
/// fail-closed for foreign ownership, provider drift, and route/display drift.
/// An orphaned route or pending display may retain its selection only with
/// matching current-boot browser/display custody. Physical proof remains required.
pub fn apply_available_retained_remote_view_route(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
    command: &mut Value,
) -> bool {
    if command.get("action").and_then(Value::as_str) != Some("remote_view_open") {
        return false;
    }

    let (
        Some(browser_id),
        Some(session_name),
        Some(route_id),
        Some(route_pool_entry_id),
        Some(display_allocation_id),
    ) = (
        handoff.browser_id.as_deref(),
        handoff.session_name.as_deref(),
        handoff.last_route_id.as_deref(),
        handoff.last_route_pool_entry_id.as_deref(),
        handoff.last_display_allocation_id.as_deref(),
    )
    else {
        return false;
    };

    let Some(route) = state.remote_view_routes.get(route_id) else {
        return false;
    };
    let route_owner_matches = match (route.browser_id.as_deref(), route.session_id.as_deref()) {
        (Some(owner_browser_id), Some(owner_session_id)) => {
            owner_browser_id == browser_id && owner_session_id == session_name
        }
        (None, None) => true,
        _ => false,
    };
    if route.id != route_id
        || !matches!(
            route.state.as_str(),
            "ready" | "pending" | "checked_out" | "orphaned"
        )
        || !route_owner_matches
        || route.display_allocation_id.as_deref() != Some(display_allocation_id)
        || handoff
            .view_stream_provider
            .as_ref()
            .is_some_and(|provider| provider != &route.provider)
    {
        return false;
    }

    let Some(display_allocation) = state.display_allocations.get(display_allocation_id) else {
        return false;
    };
    let Some(route_pool_entry) = state.route_pool.get(route_pool_entry_id) else {
        return false;
    };
    // Selecting retained locators is not a readiness claim. Recover degraded
    // presentation only when current-boot browser/display custody agrees; the
    // coordinator still proves physical display ownership and visible pixels.
    let boot = crate::process_identity::current_boot_epoch();
    let retained_custody_matches = route.browser_id.as_deref() == Some(browser_id)
        && route.session_id.as_deref() == Some(session_name)
        && display_allocation.owner_browser_id.as_deref() == Some(browser_id)
        && display_allocation.owner_session_id.as_deref() == Some(session_name)
        && display_allocation.display_name.is_some()
        && route_pool_entry
            .target
            .get("displayName")
            .and_then(Value::as_str)
            .is_none_or(|name| display_allocation.display_name.as_deref() == Some(name))
        && boot.as_deref().is_some_and(|boot| {
            display_allocation.boot_epoch.as_deref() == Some(boot)
                && state.browsers.get(browser_id).is_some_and(|browser| {
                    browser.id == browser_id
                        && browser.boot_epoch.as_deref() == Some(boot)
                        && browser.display_allocation_id.as_deref() == Some(display_allocation_id)
                        && browser.display_name == display_allocation.display_name
                })
        });
    if route.state == "orphaned" && !retained_custody_matches {
        return false;
    }
    let pool_state_matches = match route_pool_entry.state.as_str() {
        "available" => route_pool_entry.current_route_allocation_id.is_none(),
        "checked_out" | "pending" => {
            route_pool_entry.current_route_allocation_id.as_deref() == Some(route_id)
        }
        _ => false,
    };
    let target_display_matches = route_pool_entry
        .target
        .get("displayAllocationId")
        .and_then(Value::as_str)
        .map_or_else(
            || {
                (matches!(route_pool_entry.state.as_str(), "checked_out" | "pending")
                    || retained_custody_matches)
                    && route_pool_entry
                        .target
                        .get("displayName")
                        .and_then(Value::as_str)
                        .zip(display_allocation.display_name.as_deref())
                        .is_some_and(|(target, allocated)| target == allocated)
            },
            |target| target == display_allocation_id,
        );
    if route_pool_entry.id != route_pool_entry_id
        || !pool_state_matches
        || route_pool_entry.route_id != route_id
        || route_pool_entry.provider != route.provider
        || !target_display_matches
    {
        return false;
    }

    let display_owner_matches = match (
        display_allocation.owner_browser_id.as_deref(),
        display_allocation.owner_session_id.as_deref(),
    ) {
        (Some(owner_browser_id), Some(owner_session_id)) => {
            owner_browser_id == browser_id && owner_session_id == session_name
        }
        (None, None) => true,
        _ => false,
    };
    if display_allocation.id != display_allocation_id
        || !(display_allocation.state == "ready"
            || (retained_custody_matches
                && matches!(display_allocation.state.as_str(), "pending" | "orphaned")))
        || !display_owner_matches
        || !display_allocation
            .route_ids
            .iter()
            .any(|candidate| candidate == route_id)
    {
        return false;
    }

    let Some(command) = command.as_object_mut() else {
        return false;
    };
    command.insert(
        "routePoolEntryId".to_string(),
        Value::String(route_pool_entry_id.to_string()),
    );
    command.insert("routeId".to_string(), Value::String(route_id.to_string()));
    command.insert(
        "displayAllocationId".to_string(),
        Value::String(display_allocation_id.to_string()),
    );
    true
}

/// Return true only when retained service state records an intentional tab
/// close. Missing or stale targets remain eligible for best-effort recovery.
pub fn remote_view_handoff_was_explicitly_closed(
    state: &ServiceState,
    handoff: &RemoteViewHandoff,
) -> bool {
    state.tabs.values().any(|tab| {
        let same_tab = handoff.tab_id.as_deref() == Some(tab.id.as_str());
        let same_target =
            handoff.target_id.is_some() && handoff.target_id.as_deref() == tab.target_id.as_deref();
        (same_tab || same_target) && tab.lifecycle == TabLifecycle::Closed
    })
}

/// Apply the retained browser/session lane for a handoff before HTTP or MCP
/// request routing chooses the daemon that will perform resolution.
pub fn apply_remote_view_handoff_route_hints(state: &ServiceState, command: &mut Value) {
    if command.get("action").and_then(Value::as_str) != Some("service_remote_view_handoff_resolve")
    {
        return;
    }
    let Some(handoff_id) = command.get("handoffId").and_then(Value::as_str) else {
        return;
    };
    let Some(handoff) = state.remote_view_handoffs.get(handoff_id) else {
        return;
    };
    if let Some(browser_id) = handoff.browser_id.as_ref() {
        command["browserId"] = json!(browser_id);
    }
    if let Some(session_name) = handoff.session_name.as_ref() {
        command["sessionName"] = json!(session_name);
    }
}

fn route_bound_handoff_route_state(route_binding: &RemoteViewRouteBinding) -> &'static str {
    if route_bound_handoff_has_invalid_client_token(route_binding) {
        return "invalid_operator_route";
    }
    let readiness_state = route_binding.readiness.as_ref().and_then(readiness_state);
    if readiness_state.as_deref().is_some_and(|state| {
        matches!(
            state,
            "stale" | "stale_route_record" | "stale_route_pool_checkout"
        )
    }) {
        return "stale_route_record";
    }
    if route_binding
        .route_pool_entry_state
        .as_deref()
        .is_some_and(|state| state == "stale")
    {
        return "stale_route_record";
    }
    if let Some(current_route_allocation_id) = route_binding.current_route_allocation_id.as_deref()
    {
        if current_route_allocation_id != route_binding.route_id {
            return "stale_route_record";
        }
    }
    "ready"
}

fn route_bound_handoff_has_invalid_client_token(route_binding: &RemoteViewRouteBinding) -> bool {
    [
        route_binding.frame_url.as_deref(),
        route_binding.external_url.as_deref(),
        route_descriptor_url(route_binding, "localEmbedUrl").as_deref(),
        route_descriptor_url(route_binding, "dashboardEmbedUrl").as_deref(),
        route_descriptor_url(route_binding, "publicOperatorUrl").as_deref(),
        route_descriptor_url(route_binding, "externalUrl").as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|url| guacamole_client_token_state(url) == Some(false))
}

fn guacamole_client_token_state(url: &str) -> Option<bool> {
    let token = url
        .split("#/client/")
        .nth(1)?
        .split(['?', '&', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if token.is_empty() {
        return Some(false);
    }
    if !looks_like_encoded_guacamole_client_token(token) {
        return Some(true);
    }
    Some(BASE64_STANDARD.decode(token).is_ok())
}

fn looks_like_encoded_guacamole_client_token(token: &str) -> bool {
    token.len() >= 12 || token.contains('=') || token.contains("%3D")
}

fn route_bound_handoff_guacamole_state(route_binding: &RemoteViewRouteBinding) -> &'static str {
    let readiness_state = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("state"))
        .and_then(Value::as_str);
    if readiness_state.is_some_and(|state| state != "ready") {
        return "guacamole_route_unavailable";
    }
    if route_binding.frame_url.is_some()
        || route_binding.external_url.is_some()
        || readiness_state == Some("ready")
    {
        return "ready";
    }
    if matches!(&route_binding.provider, ViewStreamProvider::RdpGateway) {
        "guacamole_route_unavailable"
    } else {
        "not_checked"
    }
}

pub fn route_bound_handoff_target_url_readiness(
    expected_url: Option<&str>,
    actual_url: Option<&str>,
) -> &'static str {
    let Some(expected_url) = route_bound_handoff_normalized_url(expected_url) else {
        return "not_checked";
    };
    let Some(actual_url) = route_bound_handoff_normalized_url(actual_url) else {
        return "target_url_missing";
    };
    if expected_url == actual_url
        || actual_url.starts_with(&(expected_url.clone() + "/"))
        || expected_url.starts_with(&(actual_url.clone() + "/"))
    {
        "ready"
    } else {
        "wrong_tab"
    }
}

fn route_bound_handoff_normalized_url(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.trim_end_matches('/').to_ascii_lowercase())
}

pub fn begin_route_bound_handoff_plan_acquisition(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    inline_route_pool_entry: Option<&RoutePoolEntry>,
    acquisition_plan: &RemoteViewAcquisitionPlan,
    browser_id: &str,
    session_id: &str,
    observed_at: &str,
) -> Result<RemoteViewAcquisitionLease, String> {
    begin_route_bound_handoff_acquisition(
        repository,
        BeginRouteBoundHandoffAcquisitionInput {
            inline_route_pool_entry,
            acquisition_plan,
            browser_id,
            session_id,
            observed_at,
            default_control_input: route_bound_handoff_default_control_input_provider(
                acquisition_plan.requested_view_stream_provider,
            ),
        },
    )
}

pub fn complete_route_bound_handoff_plan_acquisition(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease: &RemoteViewAcquisitionLease,
    checkout: &Value,
    observed_at: &str,
) -> Result<RemoteViewAcquisitionLease, String> {
    restore_route_bound_handoff_lease_if_missing(repository, lease)?;
    complete_route_bound_handoff_acquisition(repository, &lease.id, checkout, observed_at)
}

fn route_bound_handoff_default_control_input_provider(
    provider: super::service_model::ViewStreamProvider,
) -> Option<ControlInputProvider> {
    let input = match provider {
        super::service_model::ViewStreamProvider::CdpScreencast => ControlInputProvider::CdpInput,
        super::service_model::ViewStreamProvider::ChromeTabWebrtc
        | super::service_model::ViewStreamProvider::VirtualDisplayWebrtc => {
            ControlInputProvider::WebrtcInput
        }
        super::service_model::ViewStreamProvider::Novnc => ControlInputProvider::VncInput,
        super::service_model::ViewStreamProvider::RdpGateway
        | super::service_model::ViewStreamProvider::ExternalUrl => {
            ControlInputProvider::ManualAttachedDesktop
        }
    };
    Some(input)
}

fn normalize_route_bound_handoff_route_binding(
    mut route_binding: RemoteViewRouteBinding,
) -> RemoteViewRouteBinding {
    let stale_acquisition_pending = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("state"))
        .and_then(Value::as_str)
        .is_some_and(|state| state == "pending")
        && route_binding
            .readiness
            .as_ref()
            .and_then(|readiness| readiness.get("component"))
            .and_then(Value::as_str)
            .is_some_and(|component| component == "remote_view_open_acquisition")
        && route_binding.current_route_allocation_id.is_none()
        && route_binding
            .route_pool_entry_state
            .as_deref()
            .is_some_and(|state| state == "available");
    if stale_acquisition_pending {
        route_binding.readiness = Some(route_binding_readiness(&route_binding));
    }
    route_binding
}

pub fn route_bound_handoff_launch_command(
    cmd: &Value,
    route_binding: &RemoteViewRouteBinding,
) -> Value {
    let mut command = command_object_with_action(cmd, "launch");
    command.remove("provider");
    command.insert("headless".to_string(), Value::Bool(false));
    command.insert(
        "browserHost".to_string(),
        Value::String("remote_headed".to_string()),
    );
    command.insert(
        "displayIsolation".to_string(),
        Value::String(route_binding.display_isolation.clone()),
    );
    command.insert(
        "viewStreamProvider".to_string(),
        json!(route_binding.provider),
    );
    command.insert(
        "controlInput".to_string(),
        Value::String("manual_attached_desktop".to_string()),
    );
    command.insert(
        "displayAllocationId".to_string(),
        Value::String(route_binding.display_allocation_id.clone()),
    );
    command.insert(
        "routeId".to_string(),
        Value::String(route_binding.route_id.clone()),
    );
    command.insert(
        "providerMode".to_string(),
        Value::String(route_binding.provider_mode.clone()),
    );
    if command
        .get("manualLoginLaunch")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        if let Some(url) = command
            .get("url")
            .and_then(Value::as_str)
            .filter(|url| !url.trim().is_empty() && !url.starts_with('-'))
            .map(str::to_string)
        {
            let mut args = command
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !args.iter().any(|arg| arg == &url) {
                args.push(url);
            }
            command.insert("args".to_string(), json!(args));
        }
    }
    if let Some(value) = route_binding.launch_display_name.clone() {
        command.insert("remoteHeadedDisplay".to_string(), Value::String(value));
    }
    insert_route_bound_handoff_route_fields(&mut command, route_binding);
    Value::Object(command)
}

pub fn route_bound_handoff_reused_browser_launch_result(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_id: &str,
) -> Value {
    json!({
        "status": "reused",
        "reused": true,
        "browserId": browser_id,
        "sessionName": session_id,
        "routeId": route_binding.route_id,
        "displayAllocationId": route_binding.display_allocation_id,
        "reason": "same_owner_checked_out_route",
    })
}

pub fn route_bound_handoff_tab_command(cmd: &Value, browser_id: &str, session_id: &str) -> Value {
    let mut command = command_object_with_action(cmd, "tab_new");
    command.insert(
        "browserId".to_string(),
        Value::String(browser_id.to_string()),
    );
    command.insert(
        "sessionName".to_string(),
        Value::String(session_id.to_string()),
    );
    let reacquire_only =
        command.get("durableResolutionMode").and_then(Value::as_str) == Some("reacquire_only");
    if !reacquire_only && !command.contains_key("url") {
        command.insert("url".to_string(), Value::String("about:blank".to_string()));
    }
    Value::Object(command)
}

pub fn route_bound_handoff_focus_command(cmd: &Value, tab: &Value, session_id: &str) -> Value {
    let mut command = command_object_with_action(cmd, "view_focus");
    command.insert(
        "sessionName".to_string(),
        Value::String(session_id.to_string()),
    );
    command.insert("maximize".to_string(), Value::Bool(true));
    command.insert("allowBringToFrontFailure".to_string(), Value::Bool(true));
    command.insert("nativeFocusOnly".to_string(), Value::Bool(true));
    let has_target_id = if let Some(target_id) = tab.get("targetId").and_then(Value::as_str) {
        command.insert("targetId".to_string(), Value::String(target_id.to_string()));
        true
    } else {
        false
    };
    if !has_target_id {
        if let Some(index) = tab.get("index").and_then(Value::as_u64) {
            command.insert("index".to_string(), Value::Number(index.into()));
        }
    }
    Value::Object(command)
}

pub fn route_bound_handoff_checkout_command(
    cmd: &Value,
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_id: &str,
) -> Value {
    let mut command = command_object_with_action(cmd, "service_remote_view_route_checkout");
    command.insert(
        "browserId".to_string(),
        Value::String(browser_id.to_string()),
    );
    command.insert(
        "sessionName".to_string(),
        Value::String(session_id.to_string()),
    );
    command.insert(
        "displayAllocationId".to_string(),
        Value::String(route_binding.display_allocation_id.clone()),
    );
    command.insert(
        "routeId".to_string(),
        Value::String(route_binding.route_id.clone()),
    );
    command.insert("provider".to_string(), json!(route_binding.provider));
    command.insert(
        "providerMode".to_string(),
        Value::String(route_binding.provider_mode.clone()),
    );
    command.insert(
        "streamId".to_string(),
        Value::String("remote-headed-view".to_string()),
    );
    insert_route_bound_handoff_route_fields(&mut command, route_binding);
    Value::Object(command)
}

pub fn route_bound_handoff_checkout_command_with_visible_window_proof(
    checkout_command: &Value,
    visible_window_proof: &Value,
) -> Value {
    let mut command = checkout_command.clone();
    if let Some(checkout) = command.as_object_mut() {
        let display_content = visible_window_proof
            .get("displayContent")
            .cloned()
            .unwrap_or(Value::Null);
        checkout.insert(
            "readiness".to_string(),
            json!({
                "state": "ready",
                "component": "remote_view_open_visible_window",
                "displayContent": display_content,
            }),
        );
        if let Some(display_content) = visible_window_proof.get("displayContent").cloned() {
            checkout.insert("displayContent".to_string(), display_content);
        }
    }
    command
}

fn command_object_with_action(cmd: &Value, action: &str) -> Map<String, Value> {
    let mut command = cmd.as_object().cloned().unwrap_or_default();
    command.insert("action".to_string(), Value::String(action.to_string()));
    command.remove("dryRun");
    command
}

fn insert_route_bound_handoff_route_fields(
    command: &mut Map<String, Value>,
    route_binding: &RemoteViewRouteBinding,
) {
    if let Some(value) = route_binding.route_pool_entry_id.clone() {
        command.insert("routePoolEntryId".to_string(), Value::String(value));
    }
    if let Some(value) = route_binding.frame_url.clone() {
        command.insert("frameUrl".to_string(), Value::String(value));
    }
    if let Some(value) = route_binding.external_url.clone() {
        command.insert("externalUrl".to_string(), Value::String(value));
    }
    if let Some(value) = route_binding.connection_id.clone() {
        command.insert("connectionId".to_string(), Value::String(value));
    }
    if let Some(value) = route_binding.connection_name.clone() {
        command.insert("connectionName".to_string(), Value::String(value));
    }
    if let Some(value) = route_binding.route_descriptor.clone() {
        command.insert("routeDescriptor".to_string(), value);
    }
}

fn route_bound_handoff_lease_id(route_id: &str, session_id: &str, observed_at: &str) -> String {
    let compact = |value: &str| {
        value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string()
    };
    format!(
        "remote-view-open:{}:{}:{}",
        compact(session_id),
        compact(route_id),
        observed_at.replace([':', '.'], "-")
    )
}

pub fn route_bound_handoff_record(input: RouteBoundHandoffRecordInput<'_>) -> Value {
    let tab_profile_id = input
        .tab
        .and_then(|tab| tab.get("profileId").or_else(|| tab.get("runtimeProfile")))
        .and_then(Value::as_str);
    let profile_id = tab_profile_id
        .or(input.intent.runtime_profile.as_deref())
        .or(input.intent.profile.as_deref());
    let profile_source = if tab_profile_id.is_some() {
        "tab"
    } else if input.intent.runtime_profile.is_some() {
        "runtime_profile"
    } else if input.intent.profile.is_some() {
        "profile"
    } else {
        "unspecified"
    };

    json!({
        "state": input.state,
        "profile": {
            "id": profile_id,
            "source": profile_source,
            "runtimeProfile": input.intent.runtime_profile.as_deref(),
            "profile": input.intent.profile.as_deref(),
            "tabProfileId": tab_profile_id,
        },
        "browser": {
            "browserId": input.browser_id,
            "sessionName": input.session_name,
            "requestedBrowserBuild": input.intent.browser_build.as_deref(),
            "browserHost": input.intent.browser_host.as_str(),
            "manualLoginLaunch": input.intent.manual_login_launch,
            "browserBuildProof": input.browser_build_proof.cloned(),
        },
        "route": {
            "routeId": input.route_binding.route_id.as_str(),
            "routePoolEntryId": input.route_binding.route_pool_entry_id.as_deref(),
            "routePoolEntryState": input.route_binding.route_pool_entry_state.as_deref(),
            "currentRouteAllocationId": input.route_binding.current_route_allocation_id.as_deref(),
            "provider": &input.route_binding.provider,
            "providerMode": input.route_binding.provider_mode.as_str(),
            "connectionId": input.route_binding.connection_id.as_deref(),
            "connectionName": input.route_binding.connection_name.as_deref(),
            "frameUrl": input.route_binding.frame_url.as_deref(),
            "externalUrl": input.route_binding.external_url.as_deref(),
            "routeDescriptor": input.route_binding.route_descriptor.as_ref(),
            "readiness": input.route_binding.readiness.as_ref(),
        },
        "display": {
            "displayAllocationId": input.route_binding.display_allocation_id.as_str(),
            "displayName": input.route_binding.launch_display_name.as_deref(),
            "displayIsolation": input.route_binding.display_isolation.as_str(),
            "displayAccess": input.route_binding.display_access.as_ref(),
        },
        "tab": input.tab.cloned(),
        "operatorVisible": input.operator_visible.clone(),
    })
}

pub fn shared_profile_acquisition_result(input: SharedProfileAcquisitionResultInput<'_>) -> Value {
    let profile_id = input.profile_id.cloned().unwrap_or(Value::Null);
    json!({
        "state": input.state,
        "policy": "shared_browser_tabs",
        "mode": input.mode,
        "action": input.action,
        "recommendedAction": input.recommended_action,
        "browserReused": input.browser_reused,
        "tabOpened": input.tab_opened,
        "waitedForProfileLease": false,
        "rejectedDuplicateProcess": false,
        "duplicateProcessAllowed": false,
        "duplicateProcessPolicy": "reject_duplicate_process",
        "browserId": input.browser_id,
        "sessionName": input.session_name,
        "profileId": profile_id,
        "requestedProfile": input.requested_profile,
        "plannedProfile": input.planned_profile,
        "requestedBrowserId": input.requested_browser_id,
        "requestedSessionName": input.requested_session_name,
        "requiresRouteHints": !input.route_hint_fields.is_empty(),
        "routeHintFields": input.route_hint_fields,
        "routeHintSource": input.route_hint_source,
        "controlSerialization": "service_queue",
        "cleanupPolicy": "close_tabs",
        "routeBound": input.route_bound,
        "routeId": input.route_id,
        "displayAllocationId": input.display_allocation_id,
        "routePoolEntryId": input.route_pool_entry_id,
        "provider": input.provider,
        "providerMode": input.provider_mode,
        "tabAcquisitionDecision": input.tab_acquisition_decision,
    })
}

pub fn route_bound_handoff_shared_acquisition(
    input: RouteBoundHandoffSharedAcquisitionInput<'_>,
) -> Value {
    let tab_profile_id = input
        .tab
        .and_then(|tab| tab.get("profileId").or_else(|| tab.get("runtimeProfile")))
        .and_then(Value::as_str);
    let profile_id = tab_profile_id
        .or(input.intent.runtime_profile.as_deref())
        .or(input.intent.profile.as_deref());
    let profile_id_value = profile_id.map(|value| Value::String(value.to_string()));
    let tab_opened = input.tab.is_some();

    shared_profile_acquisition_result(SharedProfileAcquisitionResultInput {
        state: Some(input.state),
        mode: "remote_view_open",
        action: if tab_opened {
            "opened_route_bound_handoff"
        } else {
            "planned_route_bound_handoff"
        },
        recommended_action: Some("open_shared_profile_tab"),
        browser_reused: input.reused_current_browser,
        tab_opened,
        browser_id: input.browser_id,
        session_name: input.session_name,
        profile_id: profile_id_value.as_ref(),
        requested_profile: input
            .intent
            .runtime_profile
            .as_deref()
            .or(input.intent.profile.as_deref()),
        planned_profile: profile_id,
        requested_browser_id: None,
        requested_session_name: None,
        route_hint_source: "route_bound_handoff",
        route_hint_fields: &["browserId", "sessionName", "routeId", "displayAllocationId"],
        route_bound: true,
        route_id: Some(input.route_binding.route_id.as_str()),
        display_allocation_id: Some(input.route_binding.display_allocation_id.as_str()),
        route_pool_entry_id: input.route_binding.route_pool_entry_id.as_deref(),
        provider: Some(json!(input.route_binding.provider)),
        provider_mode: Some(input.route_binding.provider_mode.as_str()),
        tab_acquisition_decision: input
            .tab
            .and_then(|tab| tab.get("tabAcquisitionDecision"))
            .and_then(Value::as_str),
    })
}

pub fn begin_route_bound_handoff_acquisition(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    input: BeginRouteBoundHandoffAcquisitionInput<'_>,
) -> Result<RemoteViewAcquisitionLease, String> {
    let lease_id = route_bound_handoff_lease_id(
        &input.acquisition_plan.selected_route_id,
        input.session_id,
        input.observed_at,
    );
    let mut lifecycle = RouteBoundLeaseLifecycle::new();
    lifecycle
        .transition_to(RouteBoundLeaseState::Planned)
        .map_err(|error| error.to_string())?;
    lifecycle
        .transition_to(RouteBoundLeaseState::Reserved)
        .map_err(|error| error.to_string())?;
    let (lease_state, lease_phase) = lifecycle.state_phase();
    let boot_epoch = crate::process_identity::current_boot_epoch();
    repository.mutate(|state| {
        let prior_state = state.clone();
        reconcile_matching_inactive_terminal_route_quarantines(
            state,
            &prior_state,
            input.observed_at,
            input.browser_id,
            input.session_id,
            &input.acquisition_plan.selected_route_id,
            &input.acquisition_plan.display_allocation_id,
        );
        if let Some(quarantined) = state.remote_view_acquisition_leases.values().find(|lease| {
            lease.state == "failed"
                && lease.phase == "rollback_incomplete"
                && (lease.browser_id == input.browser_id
                    || lease.session_id == input.session_id
                    || lease.route_id == input.acquisition_plan.selected_route_id
                    || lease.display_allocation_id == input.acquisition_plan.display_allocation_id)
        }) {
            return Err(format!(
                "route_bound_acquisition_quarantined: lease={} browser={} route={} display={}",
                quarantined.id,
                quarantined.browser_id,
                quarantined.route_id,
                quarantined.display_allocation_id
            ));
        }
        if let Some(entry) = input.inline_route_pool_entry {
            state.route_pool.insert(entry.id.clone(), entry.clone());
        }
        let previous_route_pool_entry = input
            .acquisition_plan
            .selected_route_pool_entry_id
            .as_ref()
            .and_then(|id| state.route_pool.get(id).cloned());
        let previous_display_allocation = state
            .display_allocations
            .get(&input.acquisition_plan.display_allocation_id)
            .cloned();
        let previous_remote_view_route = state
            .remote_view_routes
            .get(&input.acquisition_plan.selected_route_id)
            .cloned();
        let previous_browser_display_allocation_id = state
            .browsers
            .get(input.browser_id)
            .and_then(|browser| browser.display_allocation_id.clone());

        if let Some(route_pool_entry_id) =
            input.acquisition_plan.selected_route_pool_entry_id.as_ref()
        {
            if let Some(entry) = state.route_pool.get_mut(route_pool_entry_id) {
                entry.state = "pending".to_string();
                entry.current_route_allocation_id =
                    Some(input.acquisition_plan.selected_route_id.clone());
                entry.readiness = Some(json!({
                    "state": "pending",
                    "component": "remote_view_open_acquisition",
                    "leaseId": lease_id,
                    "updatedAt": input.observed_at,
                }));
            }
        }

        let display_allocation = state
            .display_allocations
            .entry(input.acquisition_plan.display_allocation_id.clone())
            .or_insert_with(|| DisplayAllocation {
                id: input.acquisition_plan.display_allocation_id.clone(),
                boot_epoch: boot_epoch.clone(),
                display_name: input.acquisition_plan.display_name.clone(),
                display_isolation: input
                    .acquisition_plan
                    .route_binding
                    .display_isolation
                    .clone(),
                owner_browser_id: Some(input.browser_id.to_string()),
                owner_session_id: Some(input.session_id.to_string()),
                state: "pending".to_string(),
                created_at: Some(input.observed_at.to_string()),
                updated_at: Some(input.observed_at.to_string()),
                ..DisplayAllocation::default()
            });
        display_allocation.display_name = input.acquisition_plan.display_name.clone();
        display_allocation.boot_epoch = boot_epoch.clone();
        display_allocation.display_isolation = input
            .acquisition_plan
            .route_binding
            .display_isolation
            .clone();
        display_allocation.owner_browser_id = Some(input.browser_id.to_string());
        display_allocation.owner_session_id = Some(input.session_id.to_string());
        display_allocation.state = "pending".to_string();
        display_allocation.updated_at = Some(input.observed_at.to_string());
        display_allocation.readiness = Some(json!({
            "state": "pending",
            "component": "remote_view_open_acquisition",
            "leaseId": lease_id,
            "updatedAt": input.observed_at,
        }));
        if !display_allocation
            .route_ids
            .contains(&input.acquisition_plan.selected_route_id)
        {
            display_allocation
                .route_ids
                .push(input.acquisition_plan.selected_route_id.clone());
        }

        state.remote_view_routes.insert(
            input.acquisition_plan.selected_route_id.clone(),
            RemoteViewRoute {
                id: input.acquisition_plan.selected_route_id.clone(),
                provider: input.acquisition_plan.requested_view_stream_provider,
                display_allocation_id: Some(input.acquisition_plan.display_allocation_id.clone()),
                browser_id: Some(input.browser_id.to_string()),
                session_id: Some(input.session_id.to_string()),
                route_source: if input
                    .acquisition_plan
                    .selected_route_pool_entry_id
                    .is_some()
                {
                    "pool".to_string()
                } else {
                    "retained_state".to_string()
                },
                connection_id: input.acquisition_plan.route_binding.connection_id.clone(),
                connection_name: input.acquisition_plan.route_binding.connection_name.clone(),
                frame_url: input.acquisition_plan.route_binding.frame_url.clone(),
                external_url: input.acquisition_plan.route_binding.external_url.clone(),
                route_descriptor: input
                    .acquisition_plan
                    .route_binding
                    .route_descriptor
                    .clone(),
                control_input: input.default_control_input,
                provider_mode: input.acquisition_plan.route_binding.provider_mode.clone(),
                state: "pending".to_string(),
                last_provider_event: Some("remote_view_open_acquisition_pending".to_string()),
                readiness: Some(json!({
                    "state": "pending",
                    "component": "remote_view_open_acquisition",
                    "leaseId": lease_id,
                    "updatedAt": input.observed_at,
                })),
                ..previous_remote_view_route.clone().unwrap_or_default()
            },
        );

        let lease = RemoteViewAcquisitionLease {
            id: lease_id.clone(),
            boot_epoch: boot_epoch.clone(),
            browser_id: input.browser_id.to_string(),
            session_id: input.session_id.to_string(),
            route_id: input.acquisition_plan.selected_route_id.clone(),
            display_allocation_id: input.acquisition_plan.display_allocation_id.clone(),
            route_pool_entry_id: input.acquisition_plan.selected_route_pool_entry_id.clone(),
            state: lease_state.to_string(),
            phase: lease_phase.to_string(),
            created_at: Some(input.observed_at.to_string()),
            updated_at: Some(input.observed_at.to_string()),
            previous_route_pool_entry,
            previous_display_allocation,
            previous_remote_view_route,
            previous_browser_display_allocation_id,
            ..RemoteViewAcquisitionLease::default()
        };
        state
            .remote_view_acquisition_leases
            .insert(lease_id.clone(), lease.clone());
        Ok(lease)
    })
}

pub fn planned_route_bound_handoff_response(
    input: RouteBoundHandoffPlannedResponseInput<'_>,
) -> Value {
    let route_bound_handoff = route_bound_handoff_record(RouteBoundHandoffRecordInput {
        state: "planned",
        intent: input.intent,
        route_binding: input.route_binding,
        browser_id: input.browser_id,
        session_name: input.session_name,
        operator_visible: input.operator_visible,
        tab: None,
        browser_build_proof: None,
    });
    let shared_acquisition =
        route_bound_handoff_shared_acquisition(RouteBoundHandoffSharedAcquisitionInput {
            state: "planned",
            intent: input.intent,
            route_binding: input.route_binding,
            browser_id: input.browser_id,
            session_name: input.session_name,
            tab: None,
            reused_current_browser: false,
        });

    json!({
        "status": "planned",
        "dryRun": true,
        "intent": input.intent,
        "browserId": input.browser_id,
        "sessionName": input.session_name,
        "routeId": input.route_binding.route_id,
        "displayAllocationId": input.route_binding.display_allocation_id,
        "routePoolEntryId": input.route_binding.route_pool_entry_id,
        "frameUrl": input.route_binding.frame_url,
        "externalUrl": input.route_binding.external_url,
        "routeDescriptor": input.route_binding.route_descriptor,
        "routeBinding": input.route_binding.clone(),
        "acquisitionPlan": input.acquisition_plan,
        "managedOneTimeProfile": input.managed_one_time_profile,
        "oneTimeProfileWarning": input.one_time_profile_warning,
        "operatorVisible": input.operator_visible,
        "sharedAcquisition": shared_acquisition,
        "routeBoundHandoff": route_bound_handoff,
        "launchCommand": input.launch_command,
        "tabCommand": input.tab_command,
        "checkoutCommand": input.checkout_command,
        "verification": {
            "routeBindingPlanned": true,
            "launchDisplayName": input.route_binding.launch_display_name,
            "displayIsolation": input.route_binding.display_isolation,
            "displayAccessGrant": "not_checked",
            "browserLaunchRequested": false,
            "tabOpenRequested": false,
            "routeCheckoutRequested": false,
            "visibleWindowProof": "not_checked"
        }
    })
}

pub fn opened_route_bound_handoff_response(
    input: RouteBoundHandoffOpenedResponseInput<'_>,
) -> Value {
    let service_tab_handle = input
        .tab
        .get("serviceTabHandle")
        .cloned()
        .unwrap_or(Value::Null);
    let route_bound_handoff = route_bound_handoff_record(RouteBoundHandoffRecordInput {
        state: "opened",
        intent: input.intent,
        route_binding: input.final_route_binding,
        browser_id: input.browser_id,
        session_name: input.session_name,
        operator_visible: input.final_operator_visible,
        tab: Some(input.tab),
        browser_build_proof: Some(input.browser_build_proof),
    });
    let shared_acquisition =
        route_bound_handoff_shared_acquisition(RouteBoundHandoffSharedAcquisitionInput {
            state: "opened",
            intent: input.intent,
            route_binding: input.final_route_binding,
            browser_id: input.browser_id,
            session_name: input.session_name,
            tab: Some(input.tab),
            reused_current_browser: input.reused_current_browser,
        });

    json!({
        "status": "opened",
        "dryRun": false,
        "intent": input.intent,
        "browserId": input.browser_id,
        "sessionName": input.session_name,
        "routeId": input.planned_route_binding.route_id,
        "displayAllocationId": input.planned_route_binding.display_allocation_id,
        "routePoolEntryId": input.planned_route_binding.route_pool_entry_id,
        "frameUrl": input.planned_route_binding.frame_url,
        "externalUrl": input.handoff_url,
        "providerExternalUrl": input.final_route_binding.external_url,
        "handoffId": input.handoff_id,
        "handoffUrl": input.handoff_url,
        "routeDescriptor": input.planned_route_binding.route_descriptor,
        "routeBinding": input.final_route_binding.clone(),
        "acquisitionPlan": input.acquisition_plan,
        "managedOneTimeProfile": input.managed_one_time_profile,
        "oneTimeProfileWarning": input.one_time_profile_warning,
        "operatorVisible": input.final_operator_visible,
        "preCheckoutOperatorVisible": input.pre_checkout_operator_visible,
        "finalOperatorVisible": input.final_operator_visible,
        "sharedAcquisition": shared_acquisition,
        "routeBoundHandoff": route_bound_handoff,
        "browserBuildProof": input.browser_build_proof,
        "launch": input.launch,
        "tab": input.tab,
        "serviceTabHandle": service_tab_handle,
        "focus": input.focus,
        "checkout": input.checkout,
        "acquisitionLease": input.acquisition_lease,
        "verification": {
            "routeBindingPlanned": true,
            "launchDisplayName": input.planned_route_binding.launch_display_name,
            "displayIsolation": input.planned_route_binding.display_isolation,
            "displayAccessGrant": input.display_access_grant,
            "browserLaunchRequested": !input.reused_current_browser,
            "tabOpenRequested": true,
            "routeCheckoutRequested": true,
            "visibleWindowProof": input.visible_window_proof
        }
    })
}

pub fn complete_route_bound_handoff_open(
    input: CompleteRouteBoundHandoffOpenInput<'_>,
) -> Result<Value, String> {
    let final_route_binding =
        final_route_bound_handoff_route_binding(input.planned_route_binding, input.checkout);
    let browser_build_proof =
        route_bound_handoff_browser_build_proof(input.intent, input.launch_command, input.launch);
    let handoff_url = input
        .handoff_id
        .and_then(|handoff_id| durable_remote_view_handoff_url(&final_route_binding, handoff_id));
    let (acquisition_lease, handoff_url) = finalize_route_bound_handoff_atomic(
        input.repository,
        input.lease,
        input.checkout,
        input.observed_at,
        input
            .handoff_id
            .map(|handoff_id| PersistRemoteViewHandoffInput {
                handoff_id,
                handoff_url: handoff_url.as_deref(),
                intent: input.intent,
                route_binding: &final_route_binding,
                browser_id: input.browser_id,
                session_name: input.session_name,
                tab: input.tab,
                observed_at: input.observed_at,
                dashboard_deployment_generation: input.dashboard_deployment_generation,
                retained_handoff: input.retained_handoff,
                retained_owner: input.retained_owner,
            }),
    )?;
    let acquisition_lease = serde_json::to_value(acquisition_lease)
        .map_err(|err| format!("route_bound_handoff_lease_serialize_failed: {err}"))?;

    Ok(opened_route_bound_handoff_response(
        RouteBoundHandoffOpenedResponseInput {
            handoff_id: input.handoff_id,
            handoff_url: handoff_url.as_deref(),
            intent: input.intent,
            planned_route_binding: input.planned_route_binding,
            final_route_binding: &final_route_binding,
            acquisition_plan: input.acquisition_plan,
            browser_id: input.browser_id,
            session_name: input.session_name,
            managed_one_time_profile: input.managed_one_time_profile,
            one_time_profile_warning: input.one_time_profile_warning,
            final_operator_visible: input.final_operator_visible,
            pre_checkout_operator_visible: input.pre_checkout_operator_visible,
            browser_build_proof: &browser_build_proof,
            launch: input.launch,
            tab: input.tab,
            focus: input.focus,
            checkout: input.checkout,
            acquisition_lease: &acquisition_lease,
            display_access_grant: input.display_access_grant,
            reused_current_browser: input.reused_current_browser,
            visible_window_proof: input.visible_window_proof,
        },
    ))
}

struct PersistRemoteViewHandoffInput<'a> {
    handoff_id: &'a str,
    handoff_url: Option<&'a str>,
    intent: &'a RemoteViewOpenIntent,
    route_binding: &'a RemoteViewRouteBinding,
    browser_id: &'a str,
    session_name: &'a str,
    tab: &'a Value,
    observed_at: &'a str,
    dashboard_deployment_generation: Option<&'a str>,
    retained_handoff: Option<&'a RemoteViewHandoff>,
    retained_owner: Option<&'a ProfileOwner>,
}

fn finalize_route_bound_handoff_atomic(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease: &RemoteViewAcquisitionLease,
    checkout: &Value,
    observed_at: &str,
    handoff: Option<PersistRemoteViewHandoffInput<'_>>,
) -> Result<(RemoteViewAcquisitionLease, Option<String>), String> {
    let retained_owner = handoff.as_ref().and_then(|input| input.retained_owner);
    let pending_handoff = handoff
        .as_ref()
        .map(remote_view_handoff_for_persistence)
        .transpose()?;
    repository.mutate(|state| {
        if let Some(input) = handoff.as_ref() {
            if let Some(expected) = input.retained_handoff {
                require_current_handoff(state, expected)?;
            }
            if let Some(expected_owner) = input.retained_owner {
                let owner = current_handoff_process_owner(state, input.browser_id, input.session_name)
                    .map(|(owner, _)| owner);
                if owner != Some(expected_owner)
                    || input.retained_handoff.is_some_and(|retained| {
                        remote_view_handoff_was_explicitly_closed(state, retained)
                    })
                {
                    return Err("durable_handoff_owner_changed: retained owner or target changed during resolution".into());
                }
                if pending_handoff.as_ref().is_none_or(|(_, pending)| {
                    pending.presentation_receipt.is_none()
                        || pending.target_id.as_deref()
                            != input.retained_handoff.and_then(|retained| retained.target_id.as_deref())
                }) {
                    return Err("durable_handoff_proof_incomplete: retained presentation is unverified".into());
                }
            }
        }
        state
            .remote_view_acquisition_leases
            .entry(lease.id.clone())
            .or_insert_with(|| lease.clone());
        let acquisition_lease =
            finalize_route_bound_acquisition(state, &lease.id, checkout, observed_at)?;
        if retained_owner.is_some()
            && pending_handoff.as_ref().is_none_or(|(_, pending)| {
                pending.presentation_receipt.as_ref().is_none_or(|receipt| {
                    receipt.required_stream_provider != receipt.observed_stream_provider
                        || !current_handoff_presentation_route_matches(state, receipt, pending.session_name.as_deref())
                })
            })
        {
            return Err("durable_handoff_proof_incomplete: current route does not match the presentation".into());
        }
        let mut handoff_url = None;
        if let Some((handoff_id, mut handoff)) = pending_handoff.clone() {
            let existing = state.remote_view_handoffs.get(&handoff_id);
            handoff.created_at = existing
                .and_then(|existing| existing.created_at.clone())
                .or(handoff.created_at);
            if let Some(existing) = existing {
                handoff.handoff_url = existing.handoff_url.clone().or(handoff.handoff_url);
                handoff.intent = existing.intent.clone();
                handoff.desired_url = existing
                    .desired_url
                    .clone()
                    .or_else(|| {
                        existing
                            .intent
                            .get("url")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| handoff.desired_url.clone());
            }
            if let Some(receipt) = handoff.presentation_receipt.as_mut() {
                receipt.generation = existing
                    .and_then(|existing| existing.presentation_receipt.as_ref())
                    .map(|receipt| receipt.generation.saturating_add(1))
                    .unwrap_or(1);
                let owner = retained_owner.or_else(|| {
                    state.runtime_owner_registry.owners().values().find(|owner| {
                        runtime_owner_controls_browser(state, owner, &receipt.logical_browser_id)
                            && owner.daemon_session_route
                                == handoff.session_name.as_deref().unwrap_or("")
                    })
                });
                if let Some(owner) = owner {
                    receipt.daemon_owner_generation = Some(owner.owner_generation);
                    receipt.process_instance_digest = Some(owner.process_instance_digest.clone());
                }
                handoff.last_resolution = Some(json!({
                    "status": "ready",
                    "browserId": handoff.browser_id,
                    "sessionName": handoff.session_name,
                    "tabId": handoff.tab_id,
                    "targetId": handoff.target_id,
                    "routeId": handoff.last_route_id,
                    "presentationGeneration": receipt.generation,
                    "presentationReceipt": receipt,
                }));
            }
            handoff_url = handoff.handoff_url.clone();
            state.remote_view_handoffs.insert(handoff_id, handoff);
        }
        Ok((acquisition_lease, handoff_url))
    })
}

fn remote_view_handoff_for_persistence(
    input: &PersistRemoteViewHandoffInput<'_>,
) -> Result<(String, RemoteViewHandoff), String> {
    let intent = serde_json::to_value(input.intent)
        .map_err(|error| format!("remote_view_handoff_intent_serialize_failed: {error}"))?;
    let tab_id = input
        .tab
        .get("tabId")
        .or_else(|| input.tab.get("id"))
        .or_else(|| {
            input
                .tab
                .get("serviceTabHandle")
                .and_then(|handle| handle.get("tabId"))
        })
        .and_then(Value::as_str)
        .map(str::to_string);
    let target_id = input
        .tab
        .get("targetId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let profile_id = input
        .tab
        .get("profileId")
        .or_else(|| input.tab.get("runtimeProfile"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| input.intent.runtime_profile.clone())
        .or_else(|| input.intent.profile.clone());
    let control_input =
        route_bound_handoff_default_control_input_provider(input.intent.view_stream_provider);
    let presentation_receipt = input
        .dashboard_deployment_generation
        .zip(target_id.as_deref())
        .map(
            |(dashboard_deployment_generation, target_id)| DurableHandoffPresentationReceipt {
                schema_version: "agent-browser.durable-handoff-presentation.v1".to_string(),
                generation: 0,
                dashboard_deployment_generation: dashboard_deployment_generation.to_string(),
                logical_browser_id: input.browser_id.to_string(),
                daemon_owner_generation: None,
                process_instance_digest: None,
                target_id: target_id.to_string(),
                required_stream_provider: input.intent.view_stream_provider,
                observed_stream_provider: input.route_binding.provider,
                route_id: input.route_binding.route_id.clone(),
                display_allocation_id: input.route_binding.display_allocation_id.clone(),
                observed_at: input.observed_at.to_string(),
                state: "ready".to_string(),
            },
        );

    Ok((
        input.handoff_id.to_string(),
        RemoteViewHandoff {
            id: input.handoff_id.to_string(),
            state: "ready".to_string(),
            intent,
            handoff_url: input.handoff_url.map(str::to_string),
            desired_url: input.intent.url.clone(),
            profile_id,
            browser_id: Some(input.browser_id.to_string()),
            session_name: Some(input.session_name.to_string()),
            tab_id,
            target_id,
            view_stream_provider: Some(input.intent.view_stream_provider),
            control_input,
            last_route_id: Some(input.route_binding.route_id.clone()),
            last_route_pool_entry_id: input.route_binding.route_pool_entry_id.clone(),
            last_display_allocation_id: Some(input.route_binding.display_allocation_id.clone()),
            created_at: Some(input.observed_at.to_string()),
            updated_at: Some(input.observed_at.to_string()),
            last_resolved_at: Some(input.observed_at.to_string()),
            last_resolution: Some(json!({
                "status": "ready",
                "browserId": input.browser_id,
                "sessionName": input.session_name,
                "tabId": input.tab.get("tabId").or_else(|| input.tab.get("id")),
                "targetId": input.tab.get("targetId"),
                "routeId": input.route_binding.route_id,
            })),
            presentation_receipt,
        },
    ))
}

pub fn final_route_bound_handoff_route_binding(
    original: &RemoteViewRouteBinding,
    checkout: &Value,
) -> RemoteViewRouteBinding {
    let mut binding = checkout
        .get("routeBinding")
        .cloned()
        .and_then(|value| serde_json::from_value::<RemoteViewRouteBinding>(value).ok())
        .unwrap_or_else(|| original.clone());

    if let Some(route) = checkout.get("remoteViewRoute").and_then(Value::as_object) {
        if let Some(value) = route.get("id").and_then(Value::as_str) {
            binding.route_id = value.to_string();
        }
        if let Some(value) = route.get("displayAllocationId").and_then(Value::as_str) {
            binding.display_allocation_id = value.to_string();
        }
        if let Some(value) = route.get("connectionId").and_then(Value::as_str) {
            binding.connection_id = Some(value.to_string());
        }
        if let Some(value) = route.get("connectionName").and_then(Value::as_str) {
            binding.connection_name = Some(value.to_string());
        }
        if let Some(value) = route.get("frameUrl").and_then(Value::as_str) {
            binding.frame_url = Some(value.to_string());
        }
        if let Some(value) = route.get("externalUrl").and_then(Value::as_str) {
            binding.external_url = Some(value.to_string());
        }
        if let Some(value) = route.get("routeDescriptor") {
            binding.route_descriptor = Some(value.clone());
        }
        if let Some(value) = route.get("providerMode").and_then(Value::as_str) {
            binding.provider_mode = value.to_string();
        }
        if let Some(value) = route.get("readiness") {
            binding.readiness = Some(value.clone());
        }
    }

    if let Some(entry) = checkout.get("routePoolEntry").and_then(Value::as_object) {
        if let Some(value) = entry.get("id").and_then(Value::as_str) {
            binding.route_pool_entry_id = Some(value.to_string());
        }
        if let Some(value) = entry.get("state").and_then(Value::as_str) {
            binding.route_pool_entry_state = Some(value.to_string());
        }
        binding.current_route_allocation_id = entry
            .get("currentRouteAllocationId")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(value) = entry.get("readiness") {
            binding.readiness = Some(value.clone());
        }
    }

    binding
}

pub fn route_bound_handoff_post_checkout_proof<F>(
    input: RouteBoundHandoffPostCheckoutProofInput<'_>,
    operator_visible: F,
) -> RouteBoundHandoffPostCheckoutProof
where
    F: FnOnce(&RemoteViewRouteBinding) -> Value,
{
    let final_route_binding =
        final_route_bound_handoff_route_binding(input.planned_route_binding, input.checkout);
    let final_operator_visible = operator_visible(&final_route_binding);
    let failure = route_bound_handoff_final_operator_visible_failure_if_not_ready(
        &final_route_binding,
        input.browser_id,
        input.session_name,
        &final_operator_visible,
        input.pre_checkout_operator_visible,
        input.tab,
        input.expected_url,
    );
    RouteBoundHandoffPostCheckoutProof {
        final_route_binding,
        final_operator_visible,
        failure,
    }
}

pub fn route_bound_handoff_failure_record(
    reason: &str,
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    operator_visible: &Value,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> Value {
    json!({
        "state": "failed",
        "reason": reason,
        "browser": {
            "browserId": browser_id,
            "sessionName": session_name,
        },
        "route": {
            "routeId": route_binding.route_id.as_str(),
            "routePoolEntryId": route_binding.route_pool_entry_id.as_deref(),
            "displayAllocationId": route_binding.display_allocation_id.as_str(),
            "displayName": route_binding.launch_display_name.as_deref(),
        },
        "target": {
            "expectedUrl": expected_url,
            "tab": tab.cloned(),
        },
        "operatorVisible": operator_visible.clone(),
    })
}

pub fn route_bound_handoff_cleanup_summary(cleanup: &Value, rollback: Option<&Value>) -> String {
    let summary = json!({
        "state": cleanup
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown"),
        "cleanup": cleanup,
        "leaseRollback": rollback,
    });
    serde_json::to_string(&summary).unwrap_or_else(|_| {
        cleanup
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string()
    })
}

pub fn route_bound_handoff_pending_rollback_cleanup(reason: &str) -> Value {
    json!({
        "state": "pending_after_rollback",
        "reason": reason,
    })
}

pub fn route_bound_handoff_pre_launch_failure_cleanup(reason: &str) -> Value {
    json!({
        "state": "skipped_before_browser_launch",
        "reason": reason,
    })
}

pub fn route_bound_handoff_launch_failure_cleanup(reason: &str) -> Value {
    json!({
        "state": "skipped_after_launch_failure",
        "reason": reason,
    })
}

pub fn route_bound_handoff_operator_visible_failure_cleanup(
    operator_visible: &Value,
    route_bound_handoff: &Value,
) -> Value {
    json!({
        "state": "pending_after_rollback",
        "reason": "operator_visible_proof_failed",
        "operatorVisible": operator_visible,
        "routeBoundHandoff": route_bound_handoff,
    })
}

pub fn route_bound_handoff_final_operator_visible_failure_cleanup(
    final_operator_visible: &Value,
    pre_checkout_operator_visible: &Value,
    route_bound_handoff: &Value,
) -> Value {
    json!({
        "state": "pending_after_rollback",
        "reason": "final_operator_visible_proof_failed",
        "finalOperatorVisible": final_operator_visible,
        "preCheckoutOperatorVisible": pre_checkout_operator_visible,
        "routeBoundHandoff": route_bound_handoff,
    })
}

pub fn route_bound_handoff_operator_visible_failure(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    operator_visible: &Value,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> RouteBoundHandoffProofFailure {
    let route_bound_handoff = route_bound_handoff_failure_record(
        "operator_visible_proof_failed",
        route_binding,
        browser_id,
        session_name,
        operator_visible,
        tab,
        expected_url,
    );
    let failure_state = operator_visible
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let error = format!(
        "{}: route '{}' display '{}' operator-visible proof is not ready; routeBoundHandoff={}",
        failure_state,
        route_binding.route_id,
        route_binding
            .launch_display_name
            .as_deref()
            .unwrap_or("unknown"),
        route_bound_handoff,
    );
    let cleanup = route_bound_handoff_operator_visible_failure_cleanup(
        operator_visible,
        &route_bound_handoff,
    );
    RouteBoundHandoffProofFailure { error, cleanup }
}

pub fn route_bound_handoff_operator_visible_failure_if_not_ready(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    operator_visible: &Value,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> Option<RouteBoundHandoffProofFailure> {
    operator_visible
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| *state != "ready")
        .map(|_| {
            route_bound_handoff_operator_visible_failure(
                route_binding,
                browser_id,
                session_name,
                operator_visible,
                tab,
                expected_url,
            )
        })
}

pub fn route_bound_handoff_final_operator_visible_failure(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    final_operator_visible: &Value,
    pre_checkout_operator_visible: &Value,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> RouteBoundHandoffProofFailure {
    let route_bound_handoff = route_bound_handoff_failure_record(
        "final_operator_visible_proof_failed",
        route_binding,
        browser_id,
        session_name,
        final_operator_visible,
        tab,
        expected_url,
    );
    let failure_state = final_operator_visible
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let error = format!(
        "{}: route '{}' display '{}' final operator-visible proof is not ready after route checkout; routeBoundHandoff={}; preCheckoutOperatorVisible={}",
        failure_state,
        route_binding.route_id,
        route_binding
            .launch_display_name
            .as_deref()
            .unwrap_or("unknown"),
        route_bound_handoff,
        pre_checkout_operator_visible,
    );
    let cleanup = route_bound_handoff_final_operator_visible_failure_cleanup(
        final_operator_visible,
        pre_checkout_operator_visible,
        &route_bound_handoff,
    );
    RouteBoundHandoffProofFailure { error, cleanup }
}

pub fn route_bound_handoff_final_operator_visible_failure_if_not_ready(
    route_binding: &RemoteViewRouteBinding,
    browser_id: &str,
    session_name: &str,
    final_operator_visible: &Value,
    pre_checkout_operator_visible: &Value,
    tab: Option<&Value>,
    expected_url: Option<&str>,
) -> Option<RouteBoundHandoffProofFailure> {
    final_operator_visible
        .get("state")
        .and_then(Value::as_str)
        .filter(|state| *state != "ready")
        .map(|_| {
            route_bound_handoff_final_operator_visible_failure(
                route_binding,
                browser_id,
                session_name,
                final_operator_visible,
                pre_checkout_operator_visible,
                tab,
                expected_url,
            )
        })
}

pub fn route_bound_handoff_checkout_failure() -> RouteBoundHandoffRollbackFailure {
    RouteBoundHandoffRollbackFailure {
        phase: "checkout_failed",
        cleanup: route_bound_handoff_pending_rollback_cleanup("checkout_failed"),
    }
}

pub fn route_bound_handoff_tab_open_failure() -> RouteBoundHandoffRollbackFailure {
    RouteBoundHandoffRollbackFailure {
        phase: "tab_open_failed",
        cleanup: route_bound_handoff_pending_rollback_cleanup("tab_open_failed"),
    }
}

pub fn route_bound_handoff_focus_failure() -> RouteBoundHandoffRollbackFailure {
    RouteBoundHandoffRollbackFailure {
        phase: "focus_failed",
        cleanup: route_bound_handoff_pending_rollback_cleanup("focus_failed"),
    }
}

pub fn route_bound_handoff_presentation_stage_failure() -> RouteBoundHandoffRollbackFailure {
    RouteBoundHandoffRollbackFailure {
        phase: "presentation_stage_failed",
        cleanup: route_bound_handoff_pending_rollback_cleanup("presentation_stage_failed"),
    }
}

pub fn route_bound_handoff_visible_window_proof_failure() -> RouteBoundHandoffRollbackFailure {
    RouteBoundHandoffRollbackFailure {
        phase: "proof_failed",
        cleanup: route_bound_handoff_pending_rollback_cleanup("proof_failed"),
    }
}

pub fn route_bound_handoff_failure_cleanup_plan(
    launch: &Value,
    tab: Option<&Value>,
) -> RouteBoundHandoffFailureCleanupPlan {
    if launch
        .get("reused")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return tab
            .and_then(|tab| tab.get("index"))
            .and_then(Value::as_u64)
            .map(|index| RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index })
            .unwrap_or(
                RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused {
                    reason: "opened tab index unavailable",
                },
            );
    }

    RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser
}

pub fn route_bound_handoff_skipped_failure_cleanup(
    plan: &RouteBoundHandoffFailureCleanupPlan,
) -> Option<Value> {
    match plan {
        RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused { reason } => Some(json!({
            "state": "skipped_existing_browser_reused",
            "reason": reason,
        })),
        _ => None,
    }
}

pub fn route_bound_handoff_failure_cleanup_task(
    plan: &RouteBoundHandoffFailureCleanupPlan,
    launch: &Value,
) -> RouteBoundHandoffFailureCleanupTask {
    match plan {
        RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index } => {
            RouteBoundHandoffFailureCleanupTask::CloseOpenedTab {
                index: *index,
                command: json!({ "index": index }),
            }
        }
        RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser => {
            let mut command = json!({ "action": "close" });
            for key in [
                "browserId",
                "sessionName",
                "browserPid",
                "pid",
                "runtimeProfile",
                "profileId",
            ] {
                if let Some(value) = launch.get(key) {
                    command[key] = value.clone();
                }
            }
            RouteBoundHandoffFailureCleanupTask::CloseNewBrowser { command }
        }
        RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused { .. } => {
            RouteBoundHandoffFailureCleanupTask::Skipped {
                cleanup: route_bound_handoff_skipped_failure_cleanup(plan)
                    .unwrap_or_else(|| json!({ "state": "skipped_existing_browser_reused" })),
            }
        }
    }
}

pub fn route_bound_handoff_failure_cleanup_task_result(
    task: &RouteBoundHandoffFailureCleanupTask,
    result: Result<Value, String>,
) -> Value {
    match task {
        RouteBoundHandoffFailureCleanupTask::CloseOpenedTab { index, .. } => {
            route_bound_handoff_failure_cleanup_result(
                &RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index: *index },
                result,
            )
        }
        RouteBoundHandoffFailureCleanupTask::CloseNewBrowser { .. } => {
            route_bound_handoff_failure_cleanup_result(
                &RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser,
                result,
            )
        }
        RouteBoundHandoffFailureCleanupTask::Skipped { cleanup } => cleanup.clone(),
    }
}

pub fn route_bound_handoff_failure_cleanup_result(
    plan: &RouteBoundHandoffFailureCleanupPlan,
    result: Result<Value, String>,
) -> Value {
    match (plan, result) {
        (RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index }, Ok(result)) => json!({
            "state": "closed_opened_tab",
            "index": index,
            "result": result,
        }),
        (RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index }, Err(error)) => json!({
            "state": "failed_opened_tab_close",
            "index": index,
            "error": error,
        }),
        (RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser, Ok(result)) => json!({
            "state": "closed_new_browser",
            "result": result,
        }),
        (RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser, Err(error)) => json!({
            "state": "failed_new_browser_close",
            "error": error,
        }),
        (RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused { reason }, _) => json!({
            "state": "skipped_existing_browser_reused",
            "reason": reason,
        }),
    }
}

pub fn complete_route_bound_handoff_acquisition(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease_id: &str,
    checkout: &Value,
    observed_at: &str,
) -> Result<RemoteViewAcquisitionLease, String> {
    repository
        .mutate(|state| finalize_route_bound_acquisition(state, lease_id, checkout, observed_at))
}

pub fn restore_route_bound_handoff_lease_if_missing(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease: &RemoteViewAcquisitionLease,
) -> Result<(), String> {
    repository.mutate(|state| {
        state
            .remote_view_acquisition_leases
            .entry(lease.id.clone())
            .or_insert_with(|| lease.clone());
        Ok(())
    })
}

pub fn rollback_route_bound_handoff_acquisition(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease_id: &str,
    phase: &str,
    error: &str,
    cleanup: &Value,
    observed_at: &str,
) -> Result<Value, String> {
    repository.mutate(|state| {
        let lease_snapshot = state
            .remote_view_acquisition_leases
            .get(lease_id)
            .cloned()
            .ok_or_else(|| format!("remote_view_acquisition_lease_missing: {lease_id}"))?;

        match lease_snapshot.previous_route_pool_entry.clone() {
            Some(entry) => {
                state.route_pool.insert(entry.id.clone(), entry);
            }
            None => {
                if let Some(id) = lease_snapshot.route_pool_entry_id.as_ref() {
                    state.route_pool.remove(id);
                }
            }
        }
        match lease_snapshot.previous_display_allocation.clone() {
            Some(allocation) => {
                state
                    .display_allocations
                    .insert(allocation.id.clone(), allocation);
            }
            None => {
                state
                    .display_allocations
                    .remove(&lease_snapshot.display_allocation_id);
            }
        }
        match lease_snapshot.previous_remote_view_route.clone() {
            Some(route) => {
                state.remote_view_routes.insert(route.id.clone(), route);
            }
            None => {
                state.remote_view_routes.remove(&lease_snapshot.route_id);
            }
        }
        if let Some(browser) = state.browsers.get_mut(&lease_snapshot.browser_id) {
            browser.display_allocation_id =
                lease_snapshot.previous_browser_display_allocation_id.clone();
        }

        let quarantine = json!({
            "state": "active",
            "reason": "rollback_incomplete",
            "leaseId": lease_id,
            "browserId": lease_snapshot.browser_id,
            "sessionId": lease_snapshot.session_id,
            "routeId": lease_snapshot.route_id,
            "displayAllocationId": lease_snapshot.display_allocation_id,
            "routePoolEntryId": lease_snapshot.route_pool_entry_id,
            "unconfirmedExternalEffects": cleanup,
            "updatedAt": observed_at,
        });
        let rollback = json!({
            "state": "rollback_incomplete",
            "leaseId": lease_id,
            "phase": phase,
            "routeId": lease_snapshot.route_id,
            "displayAllocationId": lease_snapshot.display_allocation_id,
            "routePoolEntryId": lease_snapshot.route_pool_entry_id,
            "restoredRoutePoolEntry": lease_snapshot.previous_route_pool_entry.is_some(),
            "restoredDisplayAllocation": lease_snapshot.previous_display_allocation.is_some(),
            "restoredRemoteViewRoute": lease_snapshot.previous_remote_view_route.is_some(),
            "restoredBrowserDisplayAllocation": lease_snapshot.previous_browser_display_allocation_id,
            "cleanup": cleanup,
            "quarantine": quarantine,
            "updatedAt": observed_at,
        });
        if let Some(route_pool_entry_id) = lease_snapshot.route_pool_entry_id.as_ref() {
            if let Some(entry) = state.route_pool.get_mut(route_pool_entry_id) {
                entry.state = "quarantined".to_string();
                entry.current_route_allocation_id = None;
                entry.readiness = Some(json!({
                    "state": "blocked",
                    "reason": "rollback_incomplete",
                    "leaseId": lease_id,
                    "updatedAt": observed_at,
                }));
            }
        }
        if let Some(lease) = state.remote_view_acquisition_leases.get_mut(lease_id) {
            let mut lifecycle =
                RouteBoundLeaseLifecycle::from_state_phase(&lease.state, &lease.phase)
                    .unwrap_or_default();
            lifecycle
                .transition_to(RouteBoundLeaseState::RollbackIncomplete)
                .map_err(|error| error.to_string())?;
            let (lease_state, lease_phase) = lifecycle.state_phase();
            lease.state = lease_state.to_string();
            lease.phase = lease_phase.to_string();
            lease.updated_at = Some(observed_at.to_string());
            lease.failed_at = Some(observed_at.to_string());
            lease.failure_reason = Some(format!(
                "rollback_incomplete: cleanup not yet confirmed after {phase}: {error}"
            ));
            lease.cleanup = Some(rollback.clone());
        }
        Ok(rollback)
    })
}

pub fn update_route_bound_handoff_acquisition_cleanup(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    lease_id: &str,
    rollback: &Value,
    cleanup: &Value,
    observed_at: &str,
) -> Result<Value, String> {
    let mut updated_rollback = rollback.clone();
    let cleanup_state = cleanup
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let rollback_incomplete = cleanup_state.starts_with("failed_")
        || cleanup
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| error.contains("rollback_incomplete"));
    if let Some(object) = updated_rollback.as_object_mut() {
        object.insert("cleanup".to_string(), cleanup.clone());
        object.insert(
            "state".to_string(),
            Value::String(
                if rollback_incomplete {
                    "rollback_incomplete"
                } else {
                    "rolled_back"
                }
                .to_string(),
            ),
        );
        object.insert(
            "updatedAt".to_string(),
            Value::String(observed_at.to_string()),
        );
    }
    repository.mutate(|state| {
        let lease_snapshot = state
            .remote_view_acquisition_leases
            .get(lease_id)
            .cloned()
            .ok_or_else(|| format!("remote_view_acquisition_lease_missing: {lease_id}"))?;
        if rollback_incomplete {
            let quarantine = json!({
                "state": "active",
                "reason": "rollback_incomplete",
                "leaseId": lease_id,
                "browserId": lease_snapshot.browser_id,
                "sessionId": lease_snapshot.session_id,
                "routeId": lease_snapshot.route_id,
                "displayAllocationId": lease_snapshot.display_allocation_id,
                "routePoolEntryId": lease_snapshot.route_pool_entry_id,
                "unconfirmedExternalEffects": cleanup,
                "updatedAt": observed_at,
            });
            if let Some(object) = updated_rollback.as_object_mut() {
                object.insert("quarantine".to_string(), quarantine.clone());
            }
            if let Some(route_pool_entry_id) = lease_snapshot.route_pool_entry_id.as_ref() {
                if let Some(entry) = state.route_pool.get_mut(route_pool_entry_id) {
                    entry.state = "quarantined".to_string();
                    entry.current_route_allocation_id = None;
                    entry.readiness = Some(json!({
                        "state": "blocked",
                        "reason": "rollback_incomplete",
                        "leaseId": lease_id,
                        "updatedAt": observed_at,
                    }));
                }
            }
            if let Some(lease) = state.remote_view_acquisition_leases.get_mut(lease_id) {
                let mut lifecycle =
                    RouteBoundLeaseLifecycle::from_state_phase(&lease.state, &lease.phase)
                        .unwrap_or_default();
                lifecycle
                    .transition_to(RouteBoundLeaseState::RollbackIncomplete)
                    .map_err(|error| error.to_string())?;
                let (lease_state, lease_phase) = lifecycle.state_phase();
                lease.state = lease_state.to_string();
                lease.phase = lease_phase.to_string();
                lease.failure_reason = Some(format!(
                    "rollback_incomplete: cleanup state {cleanup_state}"
                ));
                lease.updated_at = Some(observed_at.to_string());
                lease.failed_at = Some(observed_at.to_string());
                lease.cleanup = Some(updated_rollback.clone());
            }
        } else {
            if let Some(previous) = lease_snapshot.previous_route_pool_entry.as_ref() {
                state
                    .route_pool
                    .insert(previous.id.clone(), previous.clone());
            } else if let Some(route_pool_entry_id) = lease_snapshot.route_pool_entry_id.as_ref() {
                state.route_pool.remove(route_pool_entry_id);
            }
            if let Some(object) = updated_rollback.as_object_mut() {
                object.remove("quarantine");
            }
            if let Some(lease) = state.remote_view_acquisition_leases.get_mut(lease_id) {
                let mut lifecycle =
                    RouteBoundLeaseLifecycle::from_state_phase(&lease.state, &lease.phase)
                        .unwrap_or_default();
                lifecycle
                    .transition_to(RouteBoundLeaseState::RolledBack)
                    .map_err(|error| error.to_string())?;
                let (lease_state, lease_phase) = lifecycle.state_phase();
                lease.state = lease_state.to_string();
                lease.phase = lease_phase.to_string();
                lease.failure_reason = lease_snapshot.failure_reason.clone();
                lease.updated_at = Some(observed_at.to_string());
                lease.cleanup = Some(updated_rollback.clone());
            }
        }
        Ok(updated_rollback.clone())
    })
}

pub fn rollback_route_bound_handoff_failure(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    input: RouteBoundHandoffFailureRollbackInput<'_>,
) -> Result<Value, String> {
    restore_route_bound_handoff_lease_if_missing(repository, input.lease)?;
    rollback_route_bound_handoff_acquisition(
        repository,
        &input.lease.id,
        input.phase,
        input.error,
        input.cleanup,
        input.observed_at,
    )
}

pub fn begin_route_bound_handoff_failure_recovery(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    input: RouteBoundHandoffFailureRecoveryInput<'_>,
) -> Result<RouteBoundHandoffFailureRecovery, String> {
    let rollback = rollback_route_bound_handoff_failure(
        repository,
        RouteBoundHandoffFailureRollbackInput {
            lease: input.lease,
            phase: input.phase,
            error: input.error,
            cleanup: input.rollback_cleanup,
            observed_at: input.observed_at,
        },
    )?;
    let cleanup_plan = route_bound_handoff_failure_cleanup_plan(input.launch, input.tab);
    let cleanup_task = route_bound_handoff_failure_cleanup_task(&cleanup_plan, input.launch);
    let skipped_cleanup = route_bound_handoff_skipped_failure_cleanup(&cleanup_plan);
    Ok(RouteBoundHandoffFailureRecovery {
        rollback,
        cleanup_plan,
        cleanup_task,
        skipped_cleanup,
    })
}

pub fn route_bound_handoff_immediate_failure(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    input: RouteBoundHandoffImmediateFailureInput<'_>,
) -> Result<RouteBoundHandoffImmediateFailure, String> {
    let rollback = rollback_route_bound_handoff_failure(
        repository,
        RouteBoundHandoffFailureRollbackInput {
            lease: input.lease,
            phase: input.phase,
            error: input.error,
            cleanup: input.cleanup,
            observed_at: input.observed_at,
        },
    )?;
    let rollback = update_route_bound_handoff_acquisition_cleanup(
        repository,
        &input.lease.id,
        &rollback,
        input.cleanup,
        input.observed_at,
    )?;
    let summary = route_bound_handoff_cleanup_summary(input.cleanup, Some(&rollback));
    Ok(RouteBoundHandoffImmediateFailure { rollback, summary })
}

pub fn complete_route_bound_handoff_failure_cleanup(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    input: RouteBoundHandoffFailureCleanupInput<'_>,
) -> Result<RouteBoundHandoffFailureCleanupSummary, String> {
    let rollback = update_route_bound_handoff_acquisition_cleanup(
        repository,
        input.lease_id,
        input.rollback,
        input.cleanup,
        input.observed_at,
    )?;
    let summary = route_bound_handoff_cleanup_summary(input.cleanup, Some(&rollback));
    Ok(RouteBoundHandoffFailureCleanupSummary { rollback, summary })
}

pub fn route_bound_handoff_browser_build_proof(
    intent: &RemoteViewOpenIntent,
    launch_command: &Value,
    launch: &Value,
) -> Value {
    let normalize = agent_browser_service_model::BrowserBuild::normalize_chromiumq_label;
    let requested_build = intent.browser_build.as_deref().map(normalize);
    let launch_selection = launch_command.get("browserCapabilityLaunch");
    let selected_build = launch_selection
        .and_then(|value| value.get("browserBuild"))
        .and_then(Value::as_str)
        .map(normalize)
        .or(requested_build);
    let actual_executable_path = launch_selection
        .and_then(|value| value.get("executablePath"))
        .and_then(Value::as_str)
        .or_else(|| launch.get("executablePath").and_then(Value::as_str));
    let applied = launch_selection
        .and_then(|value| value.get("applied"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mismatch_reason = route_bound_handoff_browser_build_mismatch_reason(
        requested_build,
        selected_build,
        actual_executable_path,
    );
    let state = if mismatch_reason.is_some() {
        "mismatch"
    } else if requested_build.is_none()
        && selected_build.is_none()
        && actual_executable_path.is_none()
    {
        "not_checked"
    } else {
        "matched"
    };

    json!({
        "state": state,
        "requestedBrowserBuild": requested_build,
        "selectedBrowserBuild": selected_build,
        "actualExecutablePath": actual_executable_path,
        "browserCapabilityApplied": applied,
        "browserCapabilityLaunch": launch_selection.cloned(),
        "mismatchReason": mismatch_reason,
    })
}

fn route_bound_handoff_browser_build_mismatch_reason(
    requested_build: Option<&str>,
    selected_build: Option<&str>,
    actual_executable_path: Option<&str>,
) -> Option<&'static str> {
    if let (Some(requested), Some(selected)) = (requested_build, selected_build) {
        if requested != selected {
            return Some("selected_build_mismatch");
        }
    }
    if requested_build == Some("stock_chrome")
        && actual_executable_path
            .map(|path| {
                let path = path.to_ascii_lowercase();
                path.contains("stealth") || path.contains("chromiumq")
            })
            .unwrap_or(false)
    {
        return Some("stock_chrome_resolved_to_stealth_executable");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::remote_view::{
        normalize_remote_view_open_intent, plan_remote_view_acquisition,
    };
    use crate::native::service_model::{
        BrowserProcess, DisplayAllocation, RemoteViewRoute, RoutePoolEntry, ServiceState,
        ViewStreamProvider,
    };
    use crate::native::service_store::ServiceStateStore;
    use std::collections::BTreeMap;

    fn command_test_route_binding() -> RemoteViewRouteBinding {
        RemoteViewRouteBinding {
            route_id: "route-a".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            display_allocation_id: "display-a".to_string(),
            route_pool_entry_state: Some("available".to_string()),
            current_route_allocation_id: None,
            display_name: Some(":31".to_string()),
            launch_display_name: Some(":31".to_string()),
            display_isolation: "private_virtual_display".to_string(),
            route_user: None,
            display_access: None,
            provider: ViewStreamProvider::RdpGateway,
            provider_mode: "single_controller".to_string(),
            connection_id: Some("conn-a".to_string()),
            connection_name: Some("Route A".to_string()),
            frame_url: Some("https://dashboard.example/guacamole/#/client/route-a".to_string()),
            external_url: Some("https://guac.example/#/client/route-a".to_string()),
            route_descriptor: Some(json!({ "kind": "guacamole", "id": "route-a" })),
            readiness: None,
        }
    }

    #[test]
    fn durable_handoff_url_uses_public_origin_and_opaque_id() {
        let mut route_binding = command_test_route_binding();
        route_binding.route_descriptor = Some(json!({
            "kind": "guacamole",
            "id": "route-a",
            "publicOperatorUrl": "https://dashboard.example/operator"
        }));

        let url = durable_remote_view_handoff_url(&route_binding, "job-opaque-a")
            .expect("public operator route should produce a durable handoff URL");

        assert_eq!(url, "https://dashboard.example/remote-view/job-opaque-a");
        assert!(!url.contains("guacamole"));
        assert!(!url.contains("client"));
        assert!(!url.contains("route-a"));
    }

    #[test]
    fn durable_handoff_url_percent_encodes_client_supplied_job_id_as_one_segment() {
        let mut route_binding = command_test_route_binding();
        route_binding.route_descriptor = Some(json!({
            "kind": "guacamole",
            "id": "route-a",
            "publicOperatorUrl": "https://dashboard.example/operator"
        }));

        let url = durable_remote_view_handoff_url(&route_binding, "job/opaque?#")
            .expect("public operator route should encode an opaque handoff ID");

        assert_eq!(
            url,
            "https://dashboard.example/remote-view/job%2Fopaque%3F%23"
        );
    }

    #[test]
    fn durable_handoff_url_never_uses_provider_external_origin() {
        let route_binding = command_test_route_binding();

        assert_eq!(
            durable_remote_view_handoff_url(&route_binding, "job-opaque-a"),
            None
        );
    }

    #[test]
    fn handoff_resolution_reacquires_without_navigation_or_ephemeral_route_selectors() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            intent: json!({
                "url": "https://example.com/article",
                "browserId": "browser-a",
                "sessionName": "session-a",
                "viewStreamProvider": "rdp_gateway",
                "controlInput": "manual_attached_desktop",
                "routePoolEntryId": "pool-expired",
                "routeId": "route-expired",
                "displayAllocationId": "display-expired",
                "remoteHeadedDisplay": ":31",
                "dryRun": false
            }),
            browser_id: Some("session:browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            target_id: Some("target-a".to_string()),
            ..RemoteViewHandoff::default()
        };

        let command = remote_view_handoff_resolution_command(&handoff, "job-resolve-a", false)
            .expect("persisted intent should produce a resolution command");

        assert_eq!(command["action"], "remote_view_open");
        assert_eq!(command["remoteViewHandoffId"], "job-handoff-a");
        assert_eq!(command["serviceJobId"], "job-resolve-a");
        assert_eq!(command["browserId"], "session:browser-a");
        assert_eq!(command["sessionName"], "session-a");
        assert_eq!(command["preferredTargetId"], "target-a");
        assert_eq!(command["durableResolutionMode"], "reacquire_only");
        assert_eq!(command["url"], "https://example.com/article");
        assert!(command.get("routePoolEntryId").is_none());
        assert!(command.get("routeId").is_none());
        assert!(command.get("displayAllocationId").is_none());
        assert!(command.get("remoteHeadedDisplay").is_none());
        assert_eq!(command["viewStreamProvider"], "rdp_gateway");
        assert_eq!(command["controlInput"], "manual_attached_desktop");
        let tab_command =
            route_bound_handoff_tab_command(&command, "session:browser-a", "session-a");
        assert_eq!(tab_command["url"], "https://example.com/article");
    }

    #[test]
    fn handoff_resolution_reuses_retained_route_for_the_same_owner() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            intent: json!({
                "viewStreamProvider": "rdp_gateway",
                "controlInput": "manual_attached_desktop"
            }),
            browser_id: Some("session:browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            view_stream_provider: Some(ViewStreamProvider::RdpGateway),
            last_route_id: Some("route-a".to_string()),
            last_route_pool_entry_id: Some("pool-a".to_string()),
            last_display_allocation_id: Some("display-a".to_string()),
            ..RemoteViewHandoff::default()
        };
        let state = ServiceState {
            display_allocations: BTreeMap::from([(
                "display-a".to_string(),
                DisplayAllocation {
                    id: "display-a".to_string(),
                    display_name: Some(":31".to_string()),
                    display_isolation: "shared_display".to_string(),
                    owner_browser_id: Some("session:browser-a".to_string()),
                    owner_session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    route_ids: vec!["route-a".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-a".to_string(),
                RemoteViewRoute {
                    id: "route-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some("display-a".to_string()),
                    browser_id: Some("session:browser-a".to_string()),
                    session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "pool-a".to_string(),
                RoutePoolEntry {
                    id: "pool-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: "route-a".to_string(),
                    frame_url: Some(
                        "https://dashboard.example/guacamole/#/client/route-a".to_string(),
                    ),
                    external_url: Some(
                        "https://dashboard.example/guacamole/#/client/route-a".to_string(),
                    ),
                    target: json!({
                        "displayAllocationId": "display-a",
                        "displayName": ":31"
                    }),
                    state: "checked_out".to_string(),
                    current_route_allocation_id: Some("route-a".to_string()),
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut command = remote_view_handoff_resolution_command(&handoff, "resolve-a", false)
            .expect("persisted intent should produce a resolution command");

        assert!(apply_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
        assert_eq!(command["routePoolEntryId"], "pool-a");
        assert_eq!(command["routeId"], "route-a");
        assert_eq!(command["displayAllocationId"], "display-a");

        let intent = normalize_remote_view_open_intent(&command)
            .expect("retained route command should normalize");
        let plan =
            plan_remote_view_acquisition(&state, &intent, None, "session:browser-a", "session-a")
                .expect("retained route should bypass exhausted fresh capacity");
        assert_eq!(plan.selected_route_pool_entry_id.as_deref(), Some("pool-a"));
        assert_eq!(plan.selected_route_id, "route-a");
        assert_eq!(plan.display_allocation_id, "display-a");
    }

    #[test]
    fn handoff_resolution_discards_retained_route_for_a_foreign_owner() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            intent: json!({ "viewStreamProvider": "rdp_gateway" }),
            browser_id: Some("session:browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            view_stream_provider: Some(ViewStreamProvider::RdpGateway),
            last_route_id: Some("route-a".to_string()),
            last_route_pool_entry_id: Some("pool-a".to_string()),
            last_display_allocation_id: Some("display-a".to_string()),
            ..RemoteViewHandoff::default()
        };
        let state = ServiceState {
            display_allocations: BTreeMap::from([(
                "display-a".to_string(),
                DisplayAllocation {
                    id: "display-a".to_string(),
                    owner_browser_id: Some("session:browser-b".to_string()),
                    owner_session_id: Some("session-b".to_string()),
                    state: "ready".to_string(),
                    route_ids: vec!["route-a".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-a".to_string(),
                RemoteViewRoute {
                    id: "route-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some("display-a".to_string()),
                    browser_id: Some("session:browser-b".to_string()),
                    session_id: Some("session-b".to_string()),
                    state: "ready".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "pool-a".to_string(),
                RoutePoolEntry {
                    id: "pool-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: "route-a".to_string(),
                    state: "checked_out".to_string(),
                    current_route_allocation_id: Some("route-a".to_string()),
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut command = remote_view_handoff_resolution_command(&handoff, "resolve-a", false)
            .expect("persisted intent should produce a resolution command");

        assert!(!apply_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
        assert!(command.get("routePoolEntryId").is_none());
        assert!(command.get("routeId").is_none());
        assert!(command.get("displayAllocationId").is_none());
        assert!(!apply_available_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
    }

    #[test]
    fn handoff_resolution_prefers_an_available_retained_route_for_a_live_owner() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            intent: json!({ "viewStreamProvider": "rdp_gateway" }),
            browser_id: Some("session:browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            view_stream_provider: Some(ViewStreamProvider::RdpGateway),
            last_route_id: Some("route-b".to_string()),
            last_route_pool_entry_id: Some("pool-b".to_string()),
            last_display_allocation_id: Some("display-b".to_string()),
            ..RemoteViewHandoff::default()
        };
        let state = ServiceState {
            display_allocations: BTreeMap::from([(
                "display-b".to_string(),
                DisplayAllocation {
                    id: "display-b".to_string(),
                    owner_browser_id: Some("session:browser-a".to_string()),
                    owner_session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    route_ids: vec!["route-b".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-b".to_string(),
                RemoteViewRoute {
                    id: "route-b".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some("display-b".to_string()),
                    browser_id: Some("session:browser-a".to_string()),
                    session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "pool-b".to_string(),
                RoutePoolEntry {
                    id: "pool-b".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: "route-b".to_string(),
                    target: json!({
                        "displayAllocationId": "display-b",
                        "displayName": ":11"
                    }),
                    state: "available".to_string(),
                    current_route_allocation_id: None,
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut command = remote_view_handoff_resolution_command(&handoff, "resolve-a", false)
            .expect("persisted intent should produce a resolution command");

        assert!(!apply_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
        assert!(apply_available_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
        assert_eq!(command["routePoolEntryId"], "pool-b");
        assert_eq!(command["routeId"], "route-b");
        assert_eq!(command["displayAllocationId"], "display-b");
    }

    #[test]
    fn handoff_resolution_reuses_checked_out_route_after_canonical_target_refresh() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            intent: json!({ "viewStreamProvider": "rdp_gateway" }),
            browser_id: Some("session:browser-a".to_string()),
            session_name: Some("session-a".to_string()),
            view_stream_provider: Some(ViewStreamProvider::RdpGateway),
            last_route_id: Some("route-a".to_string()),
            last_route_pool_entry_id: Some("pool-a".to_string()),
            last_display_allocation_id: Some("display-a".to_string()),
            ..RemoteViewHandoff::default()
        };
        let state = ServiceState {
            display_allocations: BTreeMap::from([(
                "display-a".to_string(),
                DisplayAllocation {
                    id: "display-a".to_string(),
                    display_name: Some(":10".to_string()),
                    owner_browser_id: Some("session:browser-a".to_string()),
                    owner_session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    route_ids: vec!["route-a".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-a".to_string(),
                RemoteViewRoute {
                    id: "route-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some("display-a".to_string()),
                    browser_id: Some("session:browser-a".to_string()),
                    session_id: Some("session-a".to_string()),
                    state: "ready".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "pool-a".to_string(),
                RoutePoolEntry {
                    id: "pool-a".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: "route-a".to_string(),
                    target: json!({"displayName": ":10"}),
                    state: "checked_out".to_string(),
                    current_route_allocation_id: Some("route-a".to_string()),
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut command = remote_view_handoff_resolution_command(&handoff, "resolve-a", false)
            .expect("persisted intent should produce a resolution command");

        assert!(apply_available_retained_remote_view_route(
            &state,
            &handoff,
            &mut command
        ));
        assert_eq!(command["routePoolEntryId"], "pool-a");
        assert_eq!(command["routeId"], "route-a");
        assert_eq!(command["displayAllocationId"], "display-a");

        let mut recovering = state.clone();
        let boot = crate::process_identity::current_boot_epoch();
        recovering
            .remote_view_routes
            .get_mut("route-a")
            .unwrap()
            .state = "orphaned".into();
        let display = recovering.display_allocations.get_mut("display-a").unwrap();
        display.state = "pending".into();
        display.boot_epoch = boot.clone();
        recovering.browsers.insert(
            "session:browser-a".into(),
            super::super::service_model::BrowserProcess {
                id: "session:browser-a".into(),
                boot_epoch: boot,
                display_name: Some(":10".into()),
                display_allocation_id: Some("display-a".into()),
                ..Default::default()
            },
        );
        let pool = recovering.route_pool.get_mut("pool-a").unwrap();
        pool.state = "available".into();
        pool.current_route_allocation_id = None;
        pool.frame_url = Some("https://guac.example/guacamole/#/client/route-a".into());
        let recovery_command =
            || remote_view_handoff_resolution_command(&handoff, "recover-a", false).unwrap();
        let mut pinned = recovery_command();
        assert!(apply_available_retained_remote_view_route(
            &recovering,
            &handoff,
            &mut pinned
        ));
        let intent = super::super::remote_view::normalize_remote_view_open_intent(&pinned).unwrap();
        let plan = super::super::remote_view::plan_remote_view_acquisition(
            &recovering,
            &intent,
            None,
            "session:browser-a",
            "session-a",
        )
        .unwrap();
        assert_eq!(plan.selected_route_id, "route-a");
        assert_eq!(plan.display_allocation_id, "display-a");
        assert_eq!(plan.display_name.as_deref(), Some(":10"));
        assert!(plan
            .proof_required
            .iter()
            .any(|proof| proof == "x11_browser_window_visible"));
        assert_eq!(recovering.display_allocations["display-a"].state, "pending");
        for mismatch in [
            "display_owner",
            "route_owner",
            "prior_boot",
            "browser_display",
            "pool_display",
        ] {
            let mut invalid = recovering.clone();
            match mismatch {
                "display_owner" => {
                    invalid
                        .display_allocations
                        .get_mut("display-a")
                        .unwrap()
                        .owner_browser_id = Some("foreign-browser".into())
                }
                "route_owner" => {
                    invalid
                        .remote_view_routes
                        .get_mut("route-a")
                        .unwrap()
                        .browser_id = Some("foreign-browser".into())
                }
                "prior_boot" => {
                    invalid
                        .display_allocations
                        .get_mut("display-a")
                        .unwrap()
                        .boot_epoch = Some("prior-boot".into())
                }
                "browser_display" => {
                    invalid
                        .browsers
                        .get_mut("session:browser-a")
                        .unwrap()
                        .display_name = Some(":12".into())
                }
                "pool_display" => {
                    invalid.route_pool.get_mut("pool-a").unwrap().target =
                        json!({"displayAllocationId": "display-a", "displayName": ":12"})
                }
                _ => unreachable!(),
            }
            let mut rejected = recovery_command();
            let unchanged = rejected.clone();
            assert!(!apply_available_retained_remote_view_route(
                &invalid,
                &handoff,
                &mut rejected
            ));
            assert_eq!(rejected, unchanged);
        }

        let mut mismatched_state = state;
        mismatched_state
            .route_pool
            .get_mut("pool-a")
            .unwrap()
            .target = json!({"displayName": ":11"});
        let mut mismatched_command =
            remote_view_handoff_resolution_command(&handoff, "resolve-b", false)
                .expect("persisted intent should produce a second resolution command");
        assert!(!apply_available_retained_remote_view_route(
            &mismatched_state,
            &handoff,
            &mut mismatched_command
        ));
    }

    #[test]
    fn handoff_resolution_treats_deliberately_closed_tab_as_terminal() {
        let handoff = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            tab_id: Some("target:target-a".to_string()),
            target_id: Some("target-a".to_string()),
            ..RemoteViewHandoff::default()
        };
        let state = ServiceState {
            tabs: BTreeMap::from([(
                "target:target-a".to_string(),
                crate::native::service_model::BrowserTab {
                    id: "target:target-a".to_string(),
                    target_id: Some("target-a".to_string()),
                    lifecycle: crate::native::service_model::TabLifecycle::Closed,
                    ..crate::native::service_model::BrowserTab::default()
                },
            )]),
            ..ServiceState::default()
        };

        assert!(remote_view_handoff_was_explicitly_closed(&state, &handoff));
    }

    fn command_test_acquisition_plan(
        route_binding: RemoteViewRouteBinding,
    ) -> RemoteViewAcquisitionPlan {
        RemoteViewAcquisitionPlan {
            mode: "strict_operator_open".to_string(),
            reuse_policy: "test".to_string(),
            tab_policy: "open_new".to_string(),
            requested_profile: Some("shared-social".to_string()),
            requested_browser_build: Some("stock_chrome".to_string()),
            requested_browser_host: "remote_headed".to_string(),
            requested_view_stream_provider: ViewStreamProvider::RdpGateway,
            requested_control_input: "manual_attached_desktop".to_string(),
            requested_display_isolation: Some(route_binding.display_isolation.clone()),
            requested_route_pool_entry_id: route_binding.route_pool_entry_id.clone(),
            requested_route_id: Some(route_binding.route_id.clone()),
            selected_route_pool_entry_id: route_binding.route_pool_entry_id.clone(),
            selected_route_id: route_binding.route_id.clone(),
            display_allocation_id: route_binding.display_allocation_id.clone(),
            display_name: route_binding.launch_display_name.clone(),
            route_binding,
            decisions: Vec::new(),
            blockers: Vec::new(),
            proof_required: Vec::new(),
            cleanup_on_failure: Vec::new(),
            suggested_commands: Vec::new(),
        }
    }

    #[test]
    fn acquisition_converges_inactive_quarantine_before_reserving_new_route() {
        let path = std::env::temp_dir().join(format!(
            "agent-browser-handoff-quarantine-convergence-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = JsonServiceStateStore::new(path.clone());
        store
            .save(&ServiceState {
                display_allocations: BTreeMap::from([(
                    "display-a".to_string(),
                    DisplayAllocation {
                        id: "display-a".to_string(),
                        owner_browser_id: Some("session:research".to_string()),
                        owner_session_id: Some("research".to_string()),
                        state: "orphaned".to_string(),
                        route_ids: vec!["route-a".to_string()],
                        ..DisplayAllocation::default()
                    },
                )]),
                remote_view_routes: BTreeMap::from([(
                    "route-a".to_string(),
                    RemoteViewRoute {
                        id: "route-a".to_string(),
                        display_allocation_id: Some("display-a".to_string()),
                        browser_id: Some("session:research".to_string()),
                        session_id: Some("research".to_string()),
                        state: "orphaned".to_string(),
                        ..RemoteViewRoute::default()
                    },
                )]),
                route_pool: BTreeMap::from([
                    (
                        "pool-a".to_string(),
                        RoutePoolEntry {
                            id: "pool-a".to_string(),
                            route_id: "route-a".to_string(),
                            state: "available".to_string(),
                            current_route_allocation_id: None,
                            ..RoutePoolEntry::default()
                        },
                    ),
                    (
                        "pool-b".to_string(),
                        RoutePoolEntry {
                            id: "pool-b".to_string(),
                            route_id: "route-b".to_string(),
                            state: "available".to_string(),
                            current_route_allocation_id: None,
                            ..RoutePoolEntry::default()
                        },
                    ),
                ]),
                remote_view_acquisition_leases: BTreeMap::from([(
                    "lease-a".to_string(),
                    RemoteViewAcquisitionLease {
                        id: "lease-a".to_string(),
                        browser_id: "session:research".to_string(),
                        session_id: "research".to_string(),
                        route_id: "route-a".to_string(),
                        display_allocation_id: "display-a".to_string(),
                        route_pool_entry_id: Some("pool-a".to_string()),
                        state: "failed".to_string(),
                        phase: "rollback_incomplete".to_string(),
                        cleanup: Some(json!({
                            "state": "quarantined",
                            "quarantine": { "active": true },
                        })),
                        ..RemoteViewAcquisitionLease::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();
        let repository = LockedServiceStateRepository::new(store.clone());
        let mut route_binding = command_test_route_binding();
        route_binding.route_id = "route-b".to_string();
        route_binding.route_pool_entry_id = Some("pool-b".to_string());
        route_binding.display_allocation_id = "display-b".to_string();
        let acquisition_plan = command_test_acquisition_plan(route_binding);

        let lease = begin_route_bound_handoff_plan_acquisition(
            &repository,
            None,
            &acquisition_plan,
            "session:research",
            "research",
            "2026-09-01T12:00:00Z",
        )
        .unwrap();

        assert_eq!(lease.route_id, "route-b");
        let state = store.load().unwrap();
        assert_eq!(
            state.remote_view_acquisition_leases["lease-a"].phase,
            "rollback_complete"
        );
        assert_eq!(state.remote_view_routes["route-a"].state, "released");
        assert_eq!(state.display_allocations["display-a"].state, "released");
        assert_eq!(state.route_pool["pool-b"].state, "pending");

        let _ = std::fs::remove_file(path);
    }

    fn command_test_intent() -> RemoteViewOpenIntent {
        RemoteViewOpenIntent {
            url: Some("https://x.com/home".to_string()),
            runtime_profile: Some("shared-social".to_string()),
            profile: None,
            browser_id: None,
            session_name: None,
            service_name: None,
            agent_name: None,
            task_name: None,
            browser_build: Some("stealth_chrome".to_string()),
            browser_host: "remote_headed".to_string(),
            view_stream_provider: ViewStreamProvider::RdpGateway,
            control_input: "manual_attached_desktop".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            route_id: Some("route-a".to_string()),
            display_allocation_id: Some("display-a".to_string()),
            remote_headed_display: Some(":31".to_string()),
            display_isolation: Some("private_virtual_display".to_string()),
            manual_login_launch: false,
            dry_run: false,
        }
    }

    fn rollback_test_repository() -> (
        std::path::PathBuf,
        JsonServiceStateStore,
        LockedServiceStateRepository<JsonServiceStateStore>,
        RemoteViewAcquisitionLease,
    ) {
        let root = std::env::temp_dir().join(format!(
            "agent-browser-handoff-rollback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join("state.json");
        let store = JsonServiceStateStore::new(path);
        store
            .save(&ServiceState {
                route_pool: BTreeMap::from([(
                    "pool-a".to_string(),
                    RoutePoolEntry {
                        id: "pool-a".to_string(),
                        route_id: "route-a".to_string(),
                        state: "pending".to_string(),
                        current_route_allocation_id: Some("route-a".to_string()),
                        ..RoutePoolEntry::default()
                    },
                )]),
                display_allocations: BTreeMap::from([(
                    "display-a".to_string(),
                    DisplayAllocation {
                        id: "display-a".to_string(),
                        state: "pending".to_string(),
                        owner_browser_id: Some("session:a".to_string()),
                        ..DisplayAllocation::default()
                    },
                )]),
                remote_view_routes: BTreeMap::from([(
                    "route-a".to_string(),
                    RemoteViewRoute {
                        id: "route-a".to_string(),
                        state: "pending".to_string(),
                        browser_id: Some("session:a".to_string()),
                        ..RemoteViewRoute::default()
                    },
                )]),
                browsers: BTreeMap::from([(
                    "session:a".to_string(),
                    BrowserProcess {
                        id: "session:a".to_string(),
                        display_allocation_id: Some("display-a".to_string()),
                        ..BrowserProcess::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();
        let repository = LockedServiceStateRepository::new(store.clone());
        let previous_entry = RoutePoolEntry {
            id: "pool-a".to_string(),
            route_id: "route-a".to_string(),
            state: "available".to_string(),
            current_route_allocation_id: None,
            ..RoutePoolEntry::default()
        };
        let previous_display = DisplayAllocation {
            id: "display-a".to_string(),
            state: "ready".to_string(),
            owner_browser_id: Some("session:previous".to_string()),
            ..DisplayAllocation::default()
        };
        let previous_route = RemoteViewRoute {
            id: "route-a".to_string(),
            state: "ready".to_string(),
            browser_id: Some("session:previous".to_string()),
            ..RemoteViewRoute::default()
        };
        let lease = RemoteViewAcquisitionLease {
            id: "lease-a".to_string(),
            browser_id: "session:a".to_string(),
            session_id: "a".to_string(),
            route_id: "route-a".to_string(),
            display_allocation_id: "display-a".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            state: "reserved".to_string(),
            phase: "route_reserved".to_string(),
            previous_route_pool_entry: Some(previous_entry),
            previous_display_allocation: Some(previous_display),
            previous_remote_view_route: Some(previous_route),
            previous_browser_display_allocation_id: Some("display-previous".to_string()),
            ..RemoteViewAcquisitionLease::default()
        };

        (root, store, repository, lease)
    }

    #[test]
    fn handoff_plan_normalizes_route_binding_and_groups_commands() {
        let mut route_binding = command_test_route_binding();
        route_binding.readiness = Some(json!({
            "state": "pending",
            "component": "remote_view_open_acquisition",
            "leaseId": "remote-view-open:session-a:route-a:stale"
        }));
        let acquisition_plan = command_test_acquisition_plan(route_binding);

        let plan = route_bound_handoff_plan(
            &json!({
                "action": "remote_view_open",
                "url": "https://example.com/",
                "dryRun": true
            }),
            &acquisition_plan,
            "browser-a",
            "session-a",
        );

        assert_eq!(
            plan.route_binding
                .readiness
                .as_ref()
                .and_then(|readiness| readiness.get("state"))
                .and_then(Value::as_str),
            Some("ready")
        );
        assert_eq!(plan.launch_command["action"], "launch");
        assert_eq!(plan.tab_command["action"], "tab_new");
        assert_eq!(plan.tab_command["browserId"], "browser-a");
        assert_eq!(
            plan.checkout_command["action"],
            "service_remote_view_route_checkout"
        );
        assert_eq!(plan.checkout_command["routeId"], "route-a");
        assert!(plan.launch_command.get("dryRun").is_none());
    }

    #[test]
    fn operator_visible_record_reports_route_display_tab_and_guacamole_readiness() {
        let mut route_binding = command_test_route_binding();
        route_binding.readiness = Some(json!({
            "state": "ready",
            "reason": "route ready"
        }));
        let visible_window_proof = json!({
            "state": "ready",
            "displayName": ":31",
            "displayContent": {
                "state": "browser_window_visible"
            }
        });
        let tab = json!({
            "targetId": "target-a",
            "url": "https://x.com/home",
            "title": "X",
            "profileId": "shared-social",
            "targetReadiness": "ready",
            "tabAcquisitionDecision": "opened_new_tab"
        });

        let record = route_bound_handoff_operator_visible(
            &route_binding,
            "browser-a",
            "session-a",
            Some(&visible_window_proof),
            Some(&tab),
            Some("https://x.com/home"),
        );

        assert_eq!(record["state"], "ready");
        assert_eq!(record["browserId"], "browser-a");
        assert_eq!(record["target"]["urlReadiness"], "ready");
        assert_eq!(record["components"]["route"]["state"], "ready");
        assert_eq!(record["components"]["display"]["state"], "ready");
        assert_eq!(
            record["components"]["display"]["contentState"],
            "browser_window_visible"
        );
        assert_eq!(record["components"]["tab"]["state"], "ready");
        assert_eq!(record["components"]["tab"]["profileId"], Value::Null);
        assert_eq!(record["components"]["guacamole"]["state"], "ready");
        assert_eq!(record["components"]["guacamole"]["hasRouteUrl"], true);
    }

    #[test]
    fn command_builders_apply_route_bound_launch_and_checkout_fields() {
        let route_binding = command_test_route_binding();
        let cmd = json!({
            "action": "remote_view_open",
            "provider": "should-not-leak-to-launch",
            "manualLoginLaunch": true,
            "dryRun": true,
            "url": "https://example.com/"
        });

        let launch = route_bound_handoff_launch_command(&cmd, &route_binding);
        assert_eq!(launch["action"], "launch");
        assert_eq!(launch["headless"], false);
        assert_eq!(launch["browserHost"], "remote_headed");
        assert_eq!(launch["displayIsolation"], "private_virtual_display");
        assert_eq!(launch["viewStreamProvider"], "rdp_gateway");
        assert_eq!(launch["controlInput"], "manual_attached_desktop");
        assert_eq!(launch["manualLoginLaunch"], true);
        assert_eq!(launch["args"], json!(["https://example.com/"]));
        assert_eq!(launch["remoteHeadedDisplay"], ":31");
        assert_eq!(launch["routeId"], "route-a");
        assert_eq!(launch["displayAllocationId"], "display-a");
        assert_eq!(launch["routePoolEntryId"], "pool-a");
        assert_eq!(launch["connectionId"], "conn-a");
        assert!(launch.get("provider").is_none());
        assert!(launch.get("dryRun").is_none());

        let automated_launch = route_bound_handoff_launch_command(
            &json!({
                "action": "remote_view_open",
                "url": "https://example.com/"
            }),
            &route_binding,
        );
        assert!(automated_launch.get("args").is_none());

        let launch_with_existing_args = route_bound_handoff_launch_command(
            &json!({
                "action": "remote_view_open",
                "manualLoginLaunch": true,
                "url": "https://example.com/",
                "args": ["--start-maximized", "https://example.com/"]
            }),
            &route_binding,
        );
        assert_eq!(
            launch_with_existing_args["args"],
            json!(["--start-maximized", "https://example.com/"])
        );

        let checkout =
            route_bound_handoff_checkout_command(&cmd, &route_binding, "browser-a", "session-a");
        assert_eq!(checkout["action"], "service_remote_view_route_checkout");
        assert_eq!(checkout["browserId"], "browser-a");
        assert_eq!(checkout["sessionName"], "session-a");
        assert_eq!(checkout["provider"], "rdp_gateway");
        assert_eq!(checkout["providerMode"], "single_controller");
        assert_eq!(checkout["streamId"], "remote-headed-view");
        assert_eq!(checkout["routeId"], "route-a");
        assert_eq!(checkout["displayAllocationId"], "display-a");
        assert_eq!(checkout["frameUrl"], route_binding.frame_url.unwrap());
        assert_eq!(checkout["routeDescriptor"]["kind"], "guacamole");
        assert!(checkout.get("dryRun").is_none());
    }

    #[test]
    fn reused_browser_launch_result_records_route_owner_evidence() {
        let route_binding = command_test_route_binding();

        let launch = route_bound_handoff_reused_browser_launch_result(
            &route_binding,
            "browser-a",
            "session-a",
        );

        assert_eq!(launch["status"], "reused");
        assert_eq!(launch["reused"], true);
        assert_eq!(launch["browserId"], "browser-a");
        assert_eq!(launch["sessionName"], "session-a");
        assert_eq!(launch["routeId"], "route-a");
        assert_eq!(launch["displayAllocationId"], "display-a");
        assert_eq!(launch["reason"], "same_owner_checked_out_route");
    }

    #[test]
    fn checkout_command_with_visible_window_proof_attaches_readiness_and_display_content() {
        let checkout = json!({
            "action": "service_remote_view_route_checkout",
            "routeId": "route-a"
        });
        let proof = json!({
            "state": "ready",
            "displayContent": {
                "state": "browser_window_visible",
                "displayName": ":31"
            }
        });

        let command =
            route_bound_handoff_checkout_command_with_visible_window_proof(&checkout, &proof);

        assert_eq!(command["action"], "service_remote_view_route_checkout");
        assert_eq!(command["readiness"]["state"], "ready");
        assert_eq!(
            command["readiness"]["component"],
            "remote_view_open_visible_window"
        );
        assert_eq!(
            command["readiness"]["displayContent"]["state"],
            "browser_window_visible"
        );
        assert_eq!(command["displayContent"]["displayName"], ":31");
    }

    #[test]
    fn checkout_command_with_visible_window_proof_records_null_display_content_when_missing() {
        let checkout = json!({
            "action": "service_remote_view_route_checkout",
            "routeId": "route-a"
        });
        let proof = json!({
            "state": "ready"
        });

        let command =
            route_bound_handoff_checkout_command_with_visible_window_proof(&checkout, &proof);

        assert_eq!(command["readiness"]["displayContent"], Value::Null);
        assert!(command.get("displayContent").is_none());
    }

    #[test]
    fn tab_command_defaults_blank_url_for_missing_target_url() {
        let command = route_bound_handoff_tab_command(
            &json!({
                "action": "remote_view_open",
                "dryRun": true
            }),
            "browser-a",
            "session-a",
        );

        assert_eq!(command["action"], "tab_new");
        assert_eq!(command["browserId"], "browser-a");
        assert_eq!(command["sessionName"], "session-a");
        assert_eq!(command["url"], "about:blank");
        assert!(command.get("dryRun").is_none());
    }

    #[test]
    fn focus_command_prefers_target_id_over_stale_index() {
        let command = route_bound_handoff_focus_command(
            &json!({
                "action": "remote_view_open",
                "url": "https://example.com/"
            }),
            &json!({
                "targetId": "selected-target",
                "index": 1
            }),
            "remote-session",
        );

        assert_eq!(command["action"], "view_focus");
        assert_eq!(command["sessionName"], "remote-session");
        assert_eq!(command["targetId"], "selected-target");
        assert_eq!(command["allowBringToFrontFailure"], true);
        assert_eq!(command["nativeFocusOnly"], true);
        assert!(command.get("index").is_none());
    }

    #[test]
    fn focus_command_uses_index_without_target_id() {
        let command = route_bound_handoff_focus_command(
            &json!({
                "action": "remote_view_open",
                "url": "https://example.com/"
            }),
            &json!({
                "index": 0
            }),
            "remote-session",
        );

        assert_eq!(command["action"], "view_focus");
        assert_eq!(command["sessionName"], "remote-session");
        assert_eq!(command["index"], 0);
        assert!(command.get("targetId").is_none());
    }

    #[test]
    fn handoff_record_prefers_tab_profile_as_authoritative_profile() {
        let intent = RemoteViewOpenIntent {
            url: Some("https://www.facebook.com/".to_string()),
            runtime_profile: Some("shared-social".to_string()),
            profile: None,
            browser_id: None,
            session_name: None,
            service_name: None,
            agent_name: None,
            task_name: None,
            browser_build: Some("stealth_chrome".to_string()),
            browser_host: "remote_headed".to_string(),
            view_stream_provider: ViewStreamProvider::RdpGateway,
            control_input: "cdp".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            route_id: Some("route-a".to_string()),
            display_allocation_id: Some("display-a".to_string()),
            remote_headed_display: Some(":31".to_string()),
            display_isolation: Some("shared_display".to_string()),
            manual_login_launch: false,
            dry_run: false,
        };
        let route_binding = RemoteViewRouteBinding {
            route_id: "route-a".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            display_allocation_id: "display-a".to_string(),
            route_pool_entry_state: Some("checked_out".to_string()),
            current_route_allocation_id: Some("route-a".to_string()),
            display_name: Some(":31".to_string()),
            launch_display_name: Some(":31".to_string()),
            display_isolation: "shared_display".to_string(),
            route_user: None,
            display_access: None,
            provider: ViewStreamProvider::RdpGateway,
            provider_mode: "single_controller".to_string(),
            connection_id: Some("conn-a".to_string()),
            connection_name: Some("Route A".to_string()),
            frame_url: Some("https://dashboard.example/guacamole/#/client/route-a".to_string()),
            external_url: Some("https://guac.example/#/client/route-a".to_string()),
            route_descriptor: None,
            readiness: None,
        };
        let operator_visible = json!({
            "state": "ready",
            "routeId": "route-a",
            "displayAllocationId": "display-a",
        });
        let tab = json!({
            "targetId": "target-1",
            "profileId": "shared-social",
            "url": "https://www.facebook.com/",
        });

        let record = route_bound_handoff_record(RouteBoundHandoffRecordInput {
            state: "opened",
            intent: &intent,
            route_binding: &route_binding,
            browser_id: "session:rdp-a",
            session_name: "rdp-a",
            operator_visible: &operator_visible,
            tab: Some(&tab),
            browser_build_proof: None,
        });

        assert_eq!(record["profile"]["id"], "shared-social");
        assert_eq!(record["profile"]["source"], "tab");
        assert_eq!(record["browser"]["browserId"], "session:rdp-a");
        assert_eq!(record["browser"]["sessionName"], "rdp-a");
        assert_eq!(record["route"]["routeId"], "route-a");
        assert_eq!(record["display"]["displayAllocationId"], "display-a");
        assert_eq!(record["tab"]["targetId"], "target-1");
        assert_eq!(record["operatorVisible"]["state"], "ready");
    }

    #[test]
    fn cleanup_summary_includes_cleanup_and_lease_rollback() {
        let cleanup = json!({
            "state": "closed_opened_tab",
            "index": 2,
        });
        let rollback = json!({
            "state": "rolled_back",
            "leaseId": "lease-a",
        });

        let summary: Value = serde_json::from_str(&route_bound_handoff_cleanup_summary(
            &cleanup,
            Some(&rollback),
        ))
        .unwrap();

        assert_eq!(summary["state"], "closed_opened_tab");
        assert_eq!(summary["cleanup"]["index"], 2);
        assert_eq!(summary["leaseRollback"]["leaseId"], "lease-a");
    }

    #[test]
    fn failure_recovery_begins_with_rollback_and_cleanup_plan() {
        let (root, store, repository, lease) = rollback_test_repository();
        let rollback_cleanup = route_bound_handoff_pending_rollback_cleanup("proof_failed");
        let launch = json!({
            "reused": true,
            "browserId": "session:a"
        });

        let recovery = begin_route_bound_handoff_failure_recovery(
            &repository,
            RouteBoundHandoffFailureRecoveryInput {
                lease: &lease,
                phase: "proof_failed",
                error: "not visible",
                rollback_cleanup: &rollback_cleanup,
                launch: &launch,
                tab: None,
                observed_at: "2026-07-06T12:00:00Z",
            },
        )
        .unwrap();

        assert_eq!(recovery.rollback["state"], "rollback_incomplete");
        assert_eq!(
            recovery.cleanup_plan,
            RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused {
                reason: "opened tab index unavailable"
            }
        );
        assert_eq!(
            recovery.skipped_cleanup.as_ref().unwrap()["state"],
            "skipped_existing_browser_reused"
        );
        match recovery.cleanup_task {
            RouteBoundHandoffFailureCleanupTask::Skipped { cleanup } => {
                assert_eq!(cleanup["state"], "skipped_existing_browser_reused");
                assert_eq!(cleanup["reason"], "opened tab index unavailable");
            }
            other => panic!("unexpected cleanup task: {other:?}"),
        }
        let state = store.load().unwrap();
        assert_eq!(state.route_pool["pool-a"].state, "quarantined");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn immediate_failure_rolls_back_and_returns_summary() {
        let (root, store, repository, lease) = rollback_test_repository();
        let cleanup = route_bound_handoff_launch_failure_cleanup("browser_launch_failed");

        let failure = route_bound_handoff_immediate_failure(
            &repository,
            RouteBoundHandoffImmediateFailureInput {
                lease: &lease,
                phase: "browser_launch_failed",
                error: "profile lock",
                cleanup: &cleanup,
                observed_at: "2026-07-06T12:00:00Z",
            },
        )
        .unwrap();

        assert_eq!(failure.rollback["state"], "rolled_back");
        let summary: Value = serde_json::from_str(&failure.summary).unwrap();
        assert_eq!(summary["cleanup"]["state"], "skipped_after_launch_failure");
        assert_eq!(summary["leaseRollback"]["phase"], "browser_launch_failed");
        let state = store.load().unwrap();
        assert_eq!(state.display_allocations["display-a"].state, "ready");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn complete_open_finalizes_lease_and_returns_opened_response() {
        let (root, store, repository, mut lease) = rollback_test_repository();
        lease.state = "pending".to_string();
        lease.phase = "reserved".to_string();
        let mut planned_route_binding = command_test_route_binding();
        planned_route_binding.route_descriptor = Some(json!({
            "kind": "guacamole",
            "id": "route-a",
            "publicOperatorUrl": "https://dashboard.example/operator"
        }));
        let acquisition_plan = command_test_acquisition_plan(planned_route_binding.clone());
        let intent = command_test_intent();
        let operator_visible = json!({
            "state": "ready"
        });
        let checkout = json!({
            "routeId": "route-final",
            "remoteViewRouteId": "route-final",
            "displayAllocationId": "display-final",
            "routePoolEntryId": "pool-a",
            "browserId": "session:a",
            "sessionName": "a",
            "remoteViewRoute": {
                "id": "route-final",
                "displayAllocationId": "display-final",
                "readiness": {
                    "state": "ready",
                    "component": "route_bound_finalization"
                }
            }
        });
        let launch_command = json!({
            "browserCapabilityLaunch": {
                "applied": true,
                "browserBuild": "stealth_chrome",
                "executablePath": "/opt/chromium-stealthcdp/chrome"
            }
        });
        let tab = json!({
            "index": 2,
            "targetId": "target-2",
            "url": "https://x.com/home",
            "profileId": "shared-social",
            "serviceTabHandle": {
                "browserId": "session:a",
                "sessionName": "a",
                "tabId": "target:target-2",
                "targetId": "target-2",
                "valid": true
            }
        });

        let open = CompleteRouteBoundHandoffOpenInput {
            handoff_id: Some("job-handoff-a"),
            retained_handoff: None,
            retained_owner: None,
            intent: &intent,
            planned_route_binding: &planned_route_binding,
            acquisition_plan: &acquisition_plan,
            repository: &repository,
            lease: &lease,
            observed_at: "2026-07-06T12:00:00Z",
            browser_id: "session:a",
            session_name: "a",
            managed_one_time_profile: &json!({ "state": "not_used" }),
            one_time_profile_warning: &json!({ "state": "none" }),
            final_operator_visible: &operator_visible,
            pre_checkout_operator_visible: &operator_visible,
            launch_command: &launch_command,
            launch: &json!({ "status": "reused" }),
            tab: &tab,
            focus: &json!({ "focused": true }),
            checkout: &checkout,
            display_access_grant: &json!({ "state": "already_ready" }),
            reused_current_browser: true,
            visible_window_proof: &json!({ "state": "ready" }),
            dashboard_deployment_generation: Some("dashboard-a"),
        };
        let deleted = RemoteViewHandoff {
            id: "job-handoff-a".to_string(),
            ..RemoteViewHandoff::default()
        };
        let refused = complete_route_bound_handoff_open(CompleteRouteBoundHandoffOpenInput {
            retained_handoff: Some(&deleted),
            ..open
        });
        assert!(refused.unwrap_err().starts_with("durable_handoff_deleted:"));
        assert!(!store
            .load()
            .unwrap()
            .remote_view_handoffs
            .contains_key(&deleted.id));
        let response = complete_route_bound_handoff_open(open).unwrap();

        assert_eq!(response["status"], "opened");
        assert_eq!(response["routeBoundHandoff"]["state"], "opened");
        assert_eq!(
            response["routeBoundHandoff"]["route"]["routeId"],
            "route-final"
        );
        assert_eq!(response["routeBinding"]["routeId"], "route-final");
        assert_eq!(response["browserBuildProof"]["state"], "matched");
        assert_eq!(response["acquisitionLease"]["state"], "completed");
        assert_eq!(response["acquisitionLease"]["phase"], "checked_out");
        assert_eq!(response["handoffId"], "job-handoff-a");
        assert_eq!(response["serviceTabHandle"], tab["serviceTabHandle"]);
        assert_eq!(
            response["externalUrl"],
            "https://dashboard.example/remote-view/job-handoff-a"
        );
        assert_eq!(
            response["providerExternalUrl"],
            "https://guac.example/#/client/route-a"
        );
        let state = store.load().unwrap();
        assert_eq!(
            state.remote_view_acquisition_leases["lease-a"].state,
            "completed"
        );
        let handoff = &state.remote_view_handoffs["job-handoff-a"];
        assert_eq!(handoff.browser_id.as_deref(), Some("session:a"));
        assert_eq!(handoff.target_id.as_deref(), Some("target-2"));
        let presentation = handoff.presentation_receipt.as_ref().unwrap();
        assert_eq!(presentation.generation, 1);
        assert_eq!(presentation.dashboard_deployment_generation, "dashboard-a");
        assert_eq!(presentation.target_id, "target-2");
        assert_eq!(
            presentation.required_stream_provider,
            ViewStreamProvider::RdpGateway
        );
        assert_eq!(
            presentation.observed_stream_provider,
            ViewStreamProvider::RdpGateway
        );
        assert_eq!(
            handoff.handoff_url.as_deref(),
            Some("https://dashboard.example/remote-view/job-handoff-a")
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_failure_restores_lease_and_summarizes_cleanup() {
        let path = std::env::temp_dir().join(format!(
            "agent-browser-handoff-rollback-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = JsonServiceStateStore::new(path.clone());
        store
            .save(&ServiceState {
                route_pool: BTreeMap::from([(
                    "pool-a".to_string(),
                    RoutePoolEntry {
                        id: "pool-a".to_string(),
                        route_id: "route-a".to_string(),
                        state: "pending".to_string(),
                        current_route_allocation_id: Some("route-a".to_string()),
                        ..RoutePoolEntry::default()
                    },
                )]),
                display_allocations: BTreeMap::from([(
                    "display-a".to_string(),
                    DisplayAllocation {
                        id: "display-a".to_string(),
                        state: "pending".to_string(),
                        owner_browser_id: Some("session:a".to_string()),
                        ..DisplayAllocation::default()
                    },
                )]),
                remote_view_routes: BTreeMap::from([(
                    "route-a".to_string(),
                    RemoteViewRoute {
                        id: "route-a".to_string(),
                        state: "pending".to_string(),
                        browser_id: Some("session:a".to_string()),
                        ..RemoteViewRoute::default()
                    },
                )]),
                browsers: BTreeMap::from([(
                    "session:a".to_string(),
                    BrowserProcess {
                        id: "session:a".to_string(),
                        display_allocation_id: Some("display-a".to_string()),
                        ..BrowserProcess::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();
        let repository = LockedServiceStateRepository::new(store.clone());
        let previous_entry = RoutePoolEntry {
            id: "pool-a".to_string(),
            route_id: "route-a".to_string(),
            state: "available".to_string(),
            current_route_allocation_id: None,
            ..RoutePoolEntry::default()
        };
        let previous_display = DisplayAllocation {
            id: "display-a".to_string(),
            state: "ready".to_string(),
            owner_browser_id: Some("session:previous".to_string()),
            ..DisplayAllocation::default()
        };
        let previous_route = RemoteViewRoute {
            id: "route-a".to_string(),
            state: "ready".to_string(),
            browser_id: Some("session:previous".to_string()),
            ..RemoteViewRoute::default()
        };
        let lease = RemoteViewAcquisitionLease {
            id: "lease-a".to_string(),
            browser_id: "session:a".to_string(),
            session_id: "a".to_string(),
            route_id: "route-a".to_string(),
            display_allocation_id: "display-a".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            state: "reserved".to_string(),
            phase: "route_reserved".to_string(),
            previous_route_pool_entry: Some(previous_entry),
            previous_display_allocation: Some(previous_display),
            previous_remote_view_route: Some(previous_route),
            previous_browser_display_allocation_id: Some("display-previous".to_string()),
            ..RemoteViewAcquisitionLease::default()
        };
        let rollback_cleanup = json!({
            "state": "pending_after_rollback",
            "reason": "proof_failed"
        });

        let rollback = rollback_route_bound_handoff_failure(
            &repository,
            RouteBoundHandoffFailureRollbackInput {
                lease: &lease,
                phase: "proof_failed",
                error: "not visible",
                cleanup: &rollback_cleanup,
                observed_at: "2026-07-06T12:00:00Z",
            },
        )
        .unwrap();
        let pre_cleanup = store.load().unwrap();
        let pending_lease = &pre_cleanup.remote_view_acquisition_leases["lease-a"];
        assert_eq!(pending_lease.phase, "rollback_incomplete");
        assert_eq!(pre_cleanup.route_pool["pool-a"].state, "quarantined");
        assert_eq!(rollback["state"], "rollback_incomplete");
        assert_eq!(rollback["quarantine"]["state"], "active");
        let browser_cleanup = json!({
            "state": "closed_opened_tab",
            "index": 2,
        });
        let failure = complete_route_bound_handoff_failure_cleanup(
            &repository,
            RouteBoundHandoffFailureCleanupInput {
                lease_id: "lease-a",
                rollback: &rollback,
                cleanup: &browser_cleanup,
                observed_at: "2026-07-06T12:00:01Z",
            },
        )
        .unwrap();

        let state = store.load().unwrap();
        assert_eq!(state.route_pool["pool-a"].state, "available");
        assert_eq!(state.route_pool["pool-a"].current_route_allocation_id, None);
        assert_eq!(state.display_allocations["display-a"].state, "ready");
        assert_eq!(state.remote_view_routes["route-a"].state, "ready");
        assert_eq!(
            state.browsers["session:a"].display_allocation_id.as_deref(),
            Some("display-previous")
        );
        let persisted_lease = &state.remote_view_acquisition_leases["lease-a"];
        assert_eq!(persisted_lease.state, "failed");
        assert_eq!(persisted_lease.phase, "rollback_complete");
        assert_eq!(
            persisted_lease.cleanup.as_ref().unwrap()["cleanup"]["state"],
            "closed_opened_tab"
        );
        assert_eq!(failure.rollback["cleanup"]["index"], 2);
        assert!(failure.rollback.get("quarantine").is_none());
        let summary: Value = serde_json::from_str(&failure.summary).unwrap();
        assert_eq!(summary["cleanup"]["state"], "closed_opened_tab");
        assert_eq!(summary["leaseRollback"]["leaseId"], "lease-a");

        let incomplete_cleanup = json!({
            "state": "failed_opened_tab_close",
            "index": 2,
            "error": "rollback_incomplete: close confirmation missed the total deadline",
        });
        let incomplete = complete_route_bound_handoff_failure_cleanup(
            &repository,
            RouteBoundHandoffFailureCleanupInput {
                lease_id: "lease-a",
                rollback: &failure.rollback,
                cleanup: &incomplete_cleanup,
                observed_at: "2026-07-06T12:00:02Z",
            },
        )
        .unwrap();
        let quarantined = store.load().unwrap();
        assert_eq!(
            quarantined.remote_view_acquisition_leases["lease-a"].phase,
            "rollback_incomplete"
        );
        assert_eq!(quarantined.route_pool["pool-a"].state, "quarantined");
        assert_eq!(
            quarantined.route_pool["pool-a"].current_route_allocation_id,
            None
        );
        assert_eq!(incomplete.rollback["state"], "rollback_incomplete");
        assert_eq!(incomplete.rollback["quarantine"]["state"], "active");
        assert_eq!(
            incomplete.rollback["quarantine"]["unconfirmedExternalEffects"]["state"],
            "failed_opened_tab_close"
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn final_route_binding_applies_checkout_route_and_pool_readback() {
        let binding = RemoteViewRouteBinding {
            route_id: "route-planned".to_string(),
            route_pool_entry_id: Some("pool-planned".to_string()),
            display_allocation_id: "display-planned".to_string(),
            route_pool_entry_state: Some("available".to_string()),
            current_route_allocation_id: None,
            display_name: Some(":31".to_string()),
            launch_display_name: Some(":31".to_string()),
            display_isolation: "shared_display".to_string(),
            route_user: Some("agent-browser-rdp-a".to_string()),
            display_access: None,
            provider: ViewStreamProvider::RdpGateway,
            provider_mode: "single_controller".to_string(),
            connection_id: Some("conn-planned".to_string()),
            connection_name: Some("Planned Route".to_string()),
            frame_url: Some("https://dashboard.example/guac/#/client/planned".to_string()),
            external_url: Some("https://guac.example/#/client/planned".to_string()),
            route_descriptor: None,
            readiness: Some(json!({
                "state": "ready",
                "reason": "pre_checkout_ready"
            })),
        };
        let checkout = json!({
            "remoteViewRoute": {
                "id": "route-final",
                "displayAllocationId": "display-final",
                "connectionId": "conn-final",
                "connectionName": "Final Route",
                "frameUrl": "https://dashboard.example/guac/#/client/final",
                "externalUrl": "https://guac.example/#/client/final",
                "providerMode": "multi_viewer",
                "readiness": {
                    "state": "ready",
                    "component": "route_bound_finalization"
                }
            },
            "routePoolEntry": {
                "id": "pool-final",
                "state": "checked_out",
                "currentRouteAllocationId": "route-final",
                "readiness": {
                    "state": "ready",
                    "component": "route_bound_finalization"
                }
            }
        });

        let final_binding = final_route_bound_handoff_route_binding(&binding, &checkout);

        assert_eq!(final_binding.route_id, "route-final");
        assert_eq!(final_binding.display_allocation_id, "display-final");
        assert_eq!(
            final_binding.route_pool_entry_id.as_deref(),
            Some("pool-final")
        );
        assert_eq!(
            final_binding.route_pool_entry_state.as_deref(),
            Some("checked_out")
        );
        assert_eq!(
            final_binding.current_route_allocation_id.as_deref(),
            Some("route-final")
        );
        assert_eq!(final_binding.connection_id.as_deref(), Some("conn-final"));
        assert_eq!(
            final_binding.connection_name.as_deref(),
            Some("Final Route")
        );
        assert_eq!(final_binding.provider_mode, "multi_viewer");
        assert_eq!(
            final_binding.readiness.as_ref().unwrap()["component"],
            "route_bound_finalization"
        );
    }

    #[test]
    fn post_checkout_proof_derives_final_binding_and_passes_ready_proof() {
        let binding = command_test_route_binding();
        let checkout = json!({
            "remoteViewRoute": {
                "id": "route-final",
                "displayAllocationId": "display-final"
            }
        });
        let tab = json!({
            "index": 2,
            "url": "https://x.com/home"
        });

        let proof = route_bound_handoff_post_checkout_proof(
            RouteBoundHandoffPostCheckoutProofInput {
                planned_route_binding: &binding,
                checkout: &checkout,
                browser_id: "session:route-a",
                session_name: "route-a",
                pre_checkout_operator_visible: &json!({ "state": "ready" }),
                tab: Some(&tab),
                expected_url: Some("https://x.com/home"),
            },
            |final_binding| {
                json!({
                    "state": "ready",
                    "routeId": final_binding.route_id,
                    "displayAllocationId": final_binding.display_allocation_id
                })
            },
        );

        assert_eq!(proof.final_route_binding.route_id, "route-final");
        assert_eq!(proof.final_operator_visible["state"], "ready");
        assert!(proof.failure.is_none());
    }

    #[test]
    fn post_checkout_proof_returns_final_failure_when_not_ready() {
        let binding = command_test_route_binding();
        let checkout = json!({
            "remoteViewRoute": {
                "id": "route-final",
                "displayAllocationId": "display-final"
            }
        });

        let proof = route_bound_handoff_post_checkout_proof(
            RouteBoundHandoffPostCheckoutProofInput {
                planned_route_binding: &binding,
                checkout: &checkout,
                browser_id: "session:route-a",
                session_name: "route-a",
                pre_checkout_operator_visible: &json!({ "state": "ready" }),
                tab: None,
                expected_url: Some("https://x.com/home"),
            },
            |_| json!({ "state": "stale_route_record" }),
        );

        let failure = proof.failure.unwrap();
        assert!(failure.error.contains("route 'route-final'"));
        assert_eq!(
            failure.cleanup["reason"],
            "final_operator_visible_proof_failed"
        );
    }

    #[test]
    fn shared_acquisition_records_route_bound_handoff_result() {
        let intent = RemoteViewOpenIntent {
            url: Some("https://x.com/home".to_string()),
            runtime_profile: Some("last30days-facebook".to_string()),
            profile: None,
            browser_id: None,
            session_name: None,
            service_name: None,
            agent_name: None,
            task_name: None,
            browser_build: Some("chromiumQ".to_string()),
            browser_host: "remote_headed".to_string(),
            view_stream_provider: ViewStreamProvider::RdpGateway,
            control_input: "manual_attached_desktop".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            route_id: Some("route-a".to_string()),
            display_allocation_id: Some("display-a".to_string()),
            remote_headed_display: Some(":31".to_string()),
            display_isolation: Some("shared_display".to_string()),
            manual_login_launch: false,
            dry_run: false,
        };
        let route_binding = RemoteViewRouteBinding {
            route_id: "route-a".to_string(),
            route_pool_entry_id: Some("pool-a".to_string()),
            display_allocation_id: "display-a".to_string(),
            route_pool_entry_state: Some("checked_out".to_string()),
            current_route_allocation_id: Some("route-a".to_string()),
            display_name: Some(":31".to_string()),
            launch_display_name: Some(":31".to_string()),
            display_isolation: "shared_display".to_string(),
            route_user: None,
            display_access: None,
            provider: ViewStreamProvider::RdpGateway,
            provider_mode: "single_controller".to_string(),
            connection_id: Some("conn-a".to_string()),
            connection_name: Some("Route A".to_string()),
            frame_url: Some("https://dashboard.example/guacamole/#/client/route-a".to_string()),
            external_url: Some("https://guac.example/#/client/route-a".to_string()),
            route_descriptor: None,
            readiness: None,
        };
        let tab = json!({
            "targetId": "target-x",
            "profileId": "last30days-facebook",
            "tabAcquisitionDecision": "opened_new_target",
        });

        let acquisition =
            route_bound_handoff_shared_acquisition(RouteBoundHandoffSharedAcquisitionInput {
                state: "opened",
                intent: &intent,
                route_binding: &route_binding,
                browser_id: "session:social",
                session_name: "social",
                tab: Some(&tab),
                reused_current_browser: true,
            });

        assert_eq!(acquisition["policy"], "shared_browser_tabs");
        assert_eq!(acquisition["mode"], "remote_view_open");
        assert_eq!(acquisition["action"], "opened_route_bound_handoff");
        assert_eq!(acquisition["recommendedAction"], "open_shared_profile_tab");
        assert_eq!(acquisition["browserReused"], true);
        assert_eq!(acquisition["tabOpened"], true);
        assert_eq!(
            acquisition["duplicateProcessPolicy"],
            "reject_duplicate_process"
        );
        assert_eq!(acquisition["browserId"], "session:social");
        assert_eq!(acquisition["sessionName"], "social");
        assert_eq!(acquisition["profileId"], "last30days-facebook");
        assert_eq!(acquisition["requestedProfile"], "last30days-facebook");
        assert_eq!(acquisition["plannedProfile"], "last30days-facebook");
        assert_eq!(acquisition["routeBound"], true);
        assert_eq!(acquisition["routeId"], "route-a");
        assert_eq!(acquisition["displayAllocationId"], "display-a");
        assert_eq!(acquisition["routeHintFields"][2], "routeId");
        assert_eq!(acquisition["tabAcquisitionDecision"], "opened_new_target");
    }

    #[test]
    fn failure_cleanup_plan_closes_only_opened_tab_for_reused_browser() {
        let launch = json!({
            "status": "reused",
            "reused": true,
        });
        let tab = json!({
            "index": 3,
            "targetId": "target-a",
        });

        let plan = route_bound_handoff_failure_cleanup_plan(&launch, Some(&tab));

        assert_eq!(
            plan,
            RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index: 3 }
        );
        let cleanup =
            route_bound_handoff_failure_cleanup_result(&plan, Ok(json!({ "closed": true })));
        assert_eq!(cleanup["state"], "closed_opened_tab");
        assert_eq!(cleanup["index"], 3);
        assert_eq!(cleanup["result"]["closed"], true);
    }

    #[test]
    fn failure_cleanup_task_builds_opened_tab_close_command() {
        let plan = RouteBoundHandoffFailureCleanupPlan::CloseOpenedTab { index: 3 };
        let task = route_bound_handoff_failure_cleanup_task(&plan, &json!({ "reused": true }));

        match task {
            RouteBoundHandoffFailureCleanupTask::CloseOpenedTab { index, command } => {
                assert_eq!(index, 3);
                assert_eq!(command["index"], 3);
            }
            other => panic!("unexpected cleanup task: {other:?}"),
        }
    }

    #[test]
    fn failure_cleanup_task_builds_new_browser_close_command() {
        let plan = RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser;
        let task = route_bound_handoff_failure_cleanup_task(
            &plan,
            &json!({
                "browserPid": 4242,
                "runtimeProfile": "contractor-test",
            }),
        );

        match task {
            RouteBoundHandoffFailureCleanupTask::CloseNewBrowser { command } => {
                assert_eq!(command["action"], "close");
                assert_eq!(command["browserPid"], 4242);
                assert_eq!(command["runtimeProfile"], "contractor-test");
            }
            other => panic!("unexpected cleanup task: {other:?}"),
        }
    }

    #[test]
    fn failure_cleanup_task_preserves_skipped_cleanup_payload() {
        let plan = RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused {
            reason: "opened tab index unavailable",
        };
        let task = route_bound_handoff_failure_cleanup_task(&plan, &json!({ "reused": true }));

        match task {
            RouteBoundHandoffFailureCleanupTask::Skipped { cleanup } => {
                assert_eq!(cleanup["state"], "skipped_existing_browser_reused");
                assert_eq!(cleanup["reason"], "opened tab index unavailable");
            }
            other => panic!("unexpected cleanup task: {other:?}"),
        }
    }

    #[test]
    fn failure_cleanup_plan_skips_reused_browser_without_tab_index() {
        let launch = json!({
            "status": "reused",
            "reused": true,
        });
        let tab = json!({
            "targetId": "target-a",
        });

        let plan = route_bound_handoff_failure_cleanup_plan(&launch, Some(&tab));
        let cleanup = route_bound_handoff_skipped_failure_cleanup(&plan).unwrap();

        assert_eq!(
            plan,
            RouteBoundHandoffFailureCleanupPlan::SkipExistingBrowserReused {
                reason: "opened tab index unavailable"
            }
        );
        assert_eq!(cleanup["state"], "skipped_existing_browser_reused");
        assert_eq!(cleanup["reason"], "opened tab index unavailable");
    }

    #[test]
    fn failure_cleanup_plan_closes_new_browser_for_launch_result() {
        let launch = json!({
            "status": "launched",
            "browserId": "session:route-a",
        });

        let plan = route_bound_handoff_failure_cleanup_plan(&launch, None);

        assert_eq!(plan, RouteBoundHandoffFailureCleanupPlan::CloseNewBrowser);
        let cleanup =
            route_bound_handoff_failure_cleanup_result(&plan, Err("close failed".to_string()));
        assert_eq!(cleanup["state"], "failed_new_browser_close");
        assert_eq!(cleanup["error"], "close failed");
    }

    #[test]
    fn pending_rollback_cleanup_records_simple_reason() {
        let cleanup = route_bound_handoff_pending_rollback_cleanup("tab_open_failed");

        assert_eq!(cleanup["state"], "pending_after_rollback");
        assert_eq!(cleanup["reason"], "tab_open_failed");
    }

    #[test]
    fn checkout_failure_records_phase_and_cleanup_payload() {
        let failure = route_bound_handoff_checkout_failure();

        assert_eq!(failure.phase, "checkout_failed");
        assert_eq!(failure.cleanup["state"], "pending_after_rollback");
        assert_eq!(failure.cleanup["reason"], "checkout_failed");
    }

    #[test]
    fn simple_rollback_failures_record_phase_and_cleanup_payload() {
        for (failure, phase) in [
            (route_bound_handoff_tab_open_failure(), "tab_open_failed"),
            (route_bound_handoff_focus_failure(), "focus_failed"),
            (
                route_bound_handoff_visible_window_proof_failure(),
                "proof_failed",
            ),
        ] {
            assert_eq!(failure.phase, phase);
            assert_eq!(failure.cleanup["state"], "pending_after_rollback");
            assert_eq!(failure.cleanup["reason"], phase);
        }
    }

    #[test]
    fn pre_launch_failure_cleanup_records_display_access_reason() {
        let cleanup = route_bound_handoff_pre_launch_failure_cleanup("display_access_failed");

        assert_eq!(cleanup["state"], "skipped_before_browser_launch");
        assert_eq!(cleanup["reason"], "display_access_failed");
    }

    #[test]
    fn launch_failure_cleanup_records_browser_launch_reason() {
        let cleanup = route_bound_handoff_launch_failure_cleanup("browser_launch_failed");

        assert_eq!(cleanup["state"], "skipped_after_launch_failure");
        assert_eq!(cleanup["reason"], "browser_launch_failed");
    }

    #[test]
    fn operator_visible_failure_cleanup_preserves_proof_surfaces() {
        let operator_visible = json!({
            "state": "wrong_tab",
            "components": {
                "tab": {
                    "state": "wrong_url"
                }
            }
        });
        let handoff = json!({
            "state": "operator_visible_proof_failed",
            "routeId": "route-a"
        });

        let cleanup =
            route_bound_handoff_operator_visible_failure_cleanup(&operator_visible, &handoff);

        assert_eq!(cleanup["state"], "pending_after_rollback");
        assert_eq!(cleanup["reason"], "operator_visible_proof_failed");
        assert_eq!(cleanup["operatorVisible"]["state"], "wrong_tab");
        assert_eq!(cleanup["routeBoundHandoff"]["routeId"], "route-a");
    }

    #[test]
    fn operator_visible_failure_builds_error_and_cleanup_together() {
        let route_binding = command_test_route_binding();
        let operator_visible = json!({
            "state": "wrong_tab",
            "components": {
                "tab": {
                    "state": "wrong_url"
                }
            }
        });
        let tab = json!({
            "index": 2,
            "url": "https://x.com/home"
        });

        let failure = route_bound_handoff_operator_visible_failure(
            &route_binding,
            "session:route-a",
            "route-a",
            &operator_visible,
            Some(&tab),
            Some("https://x.com/home"),
        );

        assert!(failure.error.contains("wrong_tab: route 'route-a'"));
        assert!(failure.error.contains("routeBoundHandoff="));
        assert_eq!(failure.cleanup["reason"], "operator_visible_proof_failed");
        assert_eq!(failure.cleanup["operatorVisible"]["state"], "wrong_tab");
        assert_eq!(
            failure.cleanup["routeBoundHandoff"]["target"]["tab"]["index"],
            2
        );
    }

    #[test]
    fn operator_visible_failure_gate_returns_none_when_ready() {
        let route_binding = command_test_route_binding();

        let failure = route_bound_handoff_operator_visible_failure_if_not_ready(
            &route_binding,
            "session:route-a",
            "route-a",
            &json!({ "state": "ready" }),
            None,
            Some("https://x.com/home"),
        );

        assert!(failure.is_none());
    }

    #[test]
    fn operator_visible_failure_gate_builds_failure_when_not_ready() {
        let route_binding = command_test_route_binding();

        let failure = route_bound_handoff_operator_visible_failure_if_not_ready(
            &route_binding,
            "session:route-a",
            "route-a",
            &json!({ "state": "wrong_tab" }),
            None,
            Some("https://x.com/home"),
        )
        .unwrap();

        assert!(failure.error.contains("wrong_tab: route 'route-a'"));
        assert_eq!(failure.cleanup["reason"], "operator_visible_proof_failed");
    }

    #[test]
    fn final_operator_visible_failure_cleanup_preserves_pre_checkout_proof() {
        let final_operator_visible = json!({
            "state": "stale_route_record"
        });
        let pre_checkout_operator_visible = json!({
            "state": "ready"
        });
        let handoff = json!({
            "state": "final_operator_visible_proof_failed",
            "routeId": "route-a"
        });

        let cleanup = route_bound_handoff_final_operator_visible_failure_cleanup(
            &final_operator_visible,
            &pre_checkout_operator_visible,
            &handoff,
        );

        assert_eq!(cleanup["reason"], "final_operator_visible_proof_failed");
        assert_eq!(
            cleanup["finalOperatorVisible"]["state"],
            "stale_route_record"
        );
        assert_eq!(cleanup["preCheckoutOperatorVisible"]["state"], "ready");
        assert_eq!(
            cleanup["routeBoundHandoff"]["state"],
            "final_operator_visible_proof_failed"
        );
    }

    #[test]
    fn final_operator_visible_failure_builds_error_and_preserves_pre_checkout_label() {
        let route_binding = command_test_route_binding();
        let final_operator_visible = json!({
            "state": "stale_route_record"
        });
        let pre_checkout_operator_visible = json!({
            "state": "ready"
        });
        let tab = json!({
            "index": 2,
            "url": "https://x.com/home"
        });

        let failure = route_bound_handoff_final_operator_visible_failure(
            &route_binding,
            "session:route-a",
            "route-a",
            &final_operator_visible,
            &pre_checkout_operator_visible,
            Some(&tab),
            Some("https://x.com/home"),
        );

        assert!(failure
            .error
            .contains("stale_route_record: route 'route-a'"));
        assert!(failure.error.contains("preCheckoutOperatorVisible="));
        assert_eq!(
            failure.cleanup["reason"],
            "final_operator_visible_proof_failed"
        );
        assert_eq!(
            failure.cleanup["finalOperatorVisible"]["state"],
            "stale_route_record"
        );
        assert_eq!(
            failure.cleanup["preCheckoutOperatorVisible"]["state"],
            "ready"
        );
    }

    #[test]
    fn final_operator_visible_failure_gate_preserves_pre_checkout_context() {
        let route_binding = command_test_route_binding();

        let failure = route_bound_handoff_final_operator_visible_failure_if_not_ready(
            &route_binding,
            "session:route-a",
            "route-a",
            &json!({ "state": "stale_route_record" }),
            &json!({ "state": "ready" }),
            None,
            Some("https://x.com/home"),
        )
        .unwrap();

        assert!(failure.error.contains("preCheckoutOperatorVisible="));
        assert_eq!(
            failure.cleanup["reason"],
            "final_operator_visible_proof_failed"
        );
        assert_eq!(
            failure.cleanup["preCheckoutOperatorVisible"]["state"],
            "ready"
        );
    }

    #[test]
    fn browser_build_proof_flags_stock_chrome_stealth_mismatch() {
        let intent = RemoteViewOpenIntent {
            url: Some("https://direct.sos.state.tx.us/".to_string()),
            runtime_profile: None,
            profile: None,
            browser_id: None,
            session_name: None,
            service_name: Some("sosdirect".to_string()),
            agent_name: Some("codex".to_string()),
            task_name: Some("temporary-login".to_string()),
            browser_build: Some("stock_chrome".to_string()),
            browser_host: "remote_headed".to_string(),
            view_stream_provider: ViewStreamProvider::RdpGateway,
            control_input: "manual_attached_desktop".to_string(),
            route_pool_entry_id: None,
            route_id: None,
            display_allocation_id: None,
            remote_headed_display: None,
            display_isolation: Some("private_virtual_display".to_string()),
            manual_login_launch: false,
            dry_run: false,
        };
        let launch_command = json!({
            "browserBuild": "stock_chrome",
            "browserCapabilityLaunch": {
                "applied": true,
                "browserBuild": "stock_chrome",
                "executablePath": "/opt/chromium-stealthcdp/chrome"
            }
        });

        let proof = route_bound_handoff_browser_build_proof(
            &intent,
            &launch_command,
            &json!({ "launched": true }),
        );

        assert_eq!(proof["state"], "mismatch");
        assert_eq!(proof["requestedBrowserBuild"], "stock_chrome");
        assert_eq!(
            proof["mismatchReason"],
            "stock_chrome_resolved_to_stealth_executable"
        );
        assert_eq!(
            proof["actualExecutablePath"],
            "/opt/chromium-stealthcdp/chrome"
        );
    }
}
