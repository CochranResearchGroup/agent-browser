use super::compensation::{
    remote_view_open_rollback_failure_after_cleanup, RemoteViewOpenFailureCleanupInput,
};
use super::deadline::{
    route_bound_execution_error_with_cleanup, route_bound_message_error_with_cleanup,
    RouteBoundOpenExecutionError, RouteBoundOpenSupervisor, RouteBoundRuntimeIssue,
};
use super::operator_route::{remote_view_open_dry_run, route_binding_with_operator_access};
use super::planner::{
    inline_route_pool_entries_from_command, inline_route_pool_entry_from_command,
    remote_view_open_command_with_effective_intent,
    remote_view_open_ensure_managed_one_time_profile, remote_view_open_one_time_profile_warning,
    remote_view_open_persist_request_route_pool, remote_view_open_runtime_attach_launch_command,
    remote_view_open_should_reuse_current_browser,
    remote_view_open_should_reuse_current_browser_for_durable_resolution,
    service_remote_view_acquisition_plan_from_state,
};
use super::route_lifecycle::{
    handle_service_remote_view_route_release, service_remote_view_timestamp,
};
use super::runtime::{
    AdoptRetainedBrowserRequest, CheckoutRouteRequest, DaemonRouteBoundOpenRepository,
    DaemonRouteBoundOpenRuntime, DisplayAccessRequest, FocusTargetRequest, LaunchBrowserRequest,
    OperatorAccessRequest, OperatorAccessResult, RouteBoundBrowserObservation,
    RouteBoundOpenRepository, RouteBoundOpenRuntime, StageVisibleWindowRequest,
    VisibleWindowRequest,
};
use super::runtime_model::*;
use super::shared::*;
use super::target::route_bound_open_acquire_target;
use crate::native::action_runtime::runtime::terminate_runtime_browser;
use crate::native::remote_view::RemoteViewOpenIntent;
use crate::native::remote_view_handoff::{
    current_handoff_presentation_route_matches, current_handoff_process_owner,
    final_route_bound_handoff_route_binding, require_current_handoff,
    runtime_owner_controls_browser,
};
use crate::native::service_config::{
    record_profile_seeding_handoff_launch, update_profile_seeding_handoff,
    ProfileSeedingHandoffUpdate,
};
use crate::native::service_model::{profile_seeding_handoff_id, ProfileSeedingHandoffState};
use crate::native::service_store::ServiceStateRepository;
use crate::runtime_owner_transfer::ProfileOwnerState;
/// Transport-neutral attribution supplied after the ingress has authorized a
/// route-bound open. Cookies, headers, and transport sessions never cross this
/// seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteBoundOpenAuthorization {
    AuthenticatedDaemonCommand,
    Rejected,
}

impl RouteBoundOpenAuthorization {
    pub(crate) fn is_authorized(self) -> bool {
        matches!(self, Self::AuthenticatedDaemonCommand)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RouteBoundOpenAttribution {
    pub(crate) caller_id: Option<String>,
    pub(crate) service_job_id: Option<String>,
    pub(crate) dashboard_deployment_generation: Option<String>,
    /// Authenticated service identity from the current dispatch. Durable
    /// handoff intent is a locator and never supplies these authority facts.
    pub(crate) service_principal_id: Option<String>,
    pub(crate) service_principal_provenance: Option<String>,
    pub(crate) authorization: RouteBoundOpenAuthorization,
}

/// Construct attribution at the authenticated `execute_command` boundary.
/// Socket clients reach that boundary only after daemon-token validation;
/// in-process CLI and service adapters are already inside the trusted process.
pub(crate) fn route_bound_open_attribution_from_authenticated_dispatch(
    cmd: &Value,
) -> RouteBoundOpenAttribution {
    RouteBoundOpenAttribution {
        caller_id: optional_command_string(cmd, "callerId"),
        service_job_id: optional_command_string(cmd, "serviceJobId"),
        dashboard_deployment_generation: optional_command_string(
            cmd,
            "dashboardDeploymentGeneration",
        ),
        service_principal_id: optional_command_string(cmd, "servicePrincipalId"),
        service_principal_provenance: optional_command_string(cmd, "servicePrincipalProvenance"),
        authorization: RouteBoundOpenAuthorization::AuthenticatedDaemonCommand,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteBoundOpenDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolved: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reopen_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reopened_closed_tab: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) handoff_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) handoff_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) external_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) provider_external_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) browser_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
    #[serde(default, flatten)]
    pub(crate) extensions: Map<String, Value>,
}

impl RouteBoundOpenDocument {
    pub(crate) fn from_compatibility(value: Value) -> Result<Self, String> {
        if !value.is_object() {
            return Err("route-bound open outcome must be a JSON object".to_string());
        }
        serde_json::from_value(value)
            .map_err(|error| format!("route-bound open outcome has invalid typed fields: {error}"))
    }

    pub(crate) fn into_value(self) -> Value {
        serde_json::to_value(self).expect("route-bound open outcome must serialize")
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RouteBoundOpenCommand {
    record: RouteBoundCommandRecord,
}

impl RouteBoundOpenCommand {
    fn into_value(self) -> Value {
        self.record.into_value()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RouteBoundDirectOpenRequest {
    command: RouteBoundOpenCommand,
    intent: RemoteViewOpenIntent,
    dry_run: bool,
    handoff_id: Option<String>,
    prefer_existing_browser: bool,
    retained_handoff: Option<RemoteViewHandoff>,
    require_retained_browser: bool,
    manual_seeding: bool,
    dashboard_deployment_generation: Option<String>,
}

impl RouteBoundDirectOpenRequest {
    pub(crate) fn from_compatibility_command(
        mut command: Value,
        handoff_id: Option<String>,
        attribution: RouteBoundOpenAttribution,
    ) -> Result<Self, String> {
        if !attribution.authorization.is_authorized() {
            return Err("Unauthorized route-bound open invocation".to_string());
        }
        if let Some(handoff_id) = handoff_id.as_ref() {
            command["remoteViewHandoffId"] = Value::String(handoff_id.clone());
        }
        if command.get("serviceJobId").is_none() {
            if let Some(service_job_id) = attribution.service_job_id {
                command["serviceJobId"] = Value::String(service_job_id);
            }
        }
        if let Some(service_principal_id) = attribution.service_principal_id {
            command["servicePrincipalId"] = Value::String(service_principal_id);
        }
        if let Some(service_principal_provenance) = attribution.service_principal_provenance {
            command["servicePrincipalProvenance"] = Value::String(service_principal_provenance);
        }
        let intent = normalize_remote_view_open_intent(&command)?;
        let dry_run = remote_view_open_dry_run(&command);
        let manual_seeding = command
            .get("manualSeeding")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || command.get("action").and_then(Value::as_str)
                == Some("service_profile_manual_seeding_acquire");
        Ok(Self {
            command: RouteBoundOpenCommand {
                record: RouteBoundCommandRecord::from_compatibility(command, "route_bound_open")?,
            },
            intent,
            dry_run,
            handoff_id,
            prefer_existing_browser: false,
            retained_handoff: None,
            require_retained_browser: false,
            manual_seeding,
            dashboard_deployment_generation: attribution.dashboard_deployment_generation,
        })
    }

    fn prefer_existing_browser(mut self, handoff: RemoteViewHandoff) -> Self {
        self.prefer_existing_browser = true;
        self.retained_handoff = Some(handoff);
        self
    }

    fn require_retained_browser(mut self) -> Self {
        self.require_retained_browser = true;
        self
    }

    pub(crate) fn command(&self) -> Value {
        self.command.clone().into_value()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum RouteBoundOpenInvocationKind {
    DirectOpen(Box<RouteBoundDirectOpenRequest>),
    DurableResolution {
        handoff_id: String,
        allow_reopen_closed: bool,
        attribution: RouteBoundOpenAttribution,
    },
}

/// An invocation exists only after its ingress supplied an authenticated
/// daemon-command fact. The private inner enum prevents unauthorized callers
/// from assembling coordinator work and relying on a later rejection.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RouteBoundOpenInvocation {
    kind: RouteBoundOpenInvocationKind,
}

impl RouteBoundOpenInvocation {
    pub(crate) fn direct(request: RouteBoundDirectOpenRequest) -> Self {
        Self {
            kind: RouteBoundOpenInvocationKind::DirectOpen(Box::new(request)),
        }
    }

    pub(crate) fn durable_resolution(
        handoff_id: String,
        allow_reopen_closed: bool,
        attribution: RouteBoundOpenAttribution,
    ) -> Result<Self, String> {
        if !attribution.authorization.is_authorized() {
            return Err("Unauthorized route-bound open invocation".to_string());
        }
        Ok(Self {
            kind: RouteBoundOpenInvocationKind::DurableResolution {
                handoff_id,
                allow_reopen_closed,
                attribution,
            },
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteBoundOpenBlocker {
    pub(crate) code: String,
    pub(crate) message: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RouteBoundOpenCompensation {
    pub(crate) state: String,
    pub(crate) evidence: Value,
}
/// Complete typed result set for direct opens and durable resolution.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RouteBoundOpenOutcome {
    Planned {
        plan: RouteBoundOpenDocument,
    },
    NotFound {
        result: RouteBoundOpenDocument,
    },
    ExplicitlyClosed {
        result: RouteBoundOpenDocument,
    },
    Reopened {
        opened: RouteBoundOpenDocument,
    },
    Opened {
        opened: RouteBoundOpenDocument,
    },
    Converging {
        result: RouteBoundOpenDocument,
    },
    RolledBack {
        blocker: RouteBoundOpenBlocker,
        compensation: RouteBoundOpenCompensation,
        compatibility_error: String,
    },
}
impl RouteBoundOpenOutcome {
    pub(crate) fn into_compatibility_result(self) -> Result<Value, String> {
        match self {
            Self::Planned { plan }
            | Self::NotFound { result: plan }
            | Self::ExplicitlyClosed { result: plan }
            | Self::Converging { result: plan }
            | Self::Reopened { opened: plan }
            | Self::Opened { opened: plan } => Ok(plan.into_value()),
            Self::RolledBack {
                blocker,
                compensation,
                compatibility_error,
            } => Err(format!(
                "{compatibility_error}; route_bound_blocker_code={}; route_bound_compensation_state={}",
                blocker.code, compensation.state
            )),
        }
    }
}
/// One deep interface owns planning, acquisition, proof, compensation, and
/// durable resolution. Callers cannot invoke those phases independently.
pub(crate) struct RouteBoundOpenCoordinator;
impl RouteBoundOpenCoordinator {
    pub(crate) async fn open<R: RouteBoundOpenRuntime, P: RouteBoundOpenRepository>(
        invocation: RouteBoundOpenInvocation,
        runtime: &mut R,
        repository: &P,
        supervisor: &RouteBoundOpenSupervisor,
    ) -> Result<RouteBoundOpenOutcome, String> {
        match invocation.kind {
            RouteBoundOpenInvocationKind::DirectOpen(request) => {
                match execute_direct_open(*request, runtime, repository, supervisor).await {
                    Ok(RouteBoundDirectOpenResult::Planned(plan)) => {
                        Ok(RouteBoundOpenOutcome::Planned { plan })
                    }
                    Ok(RouteBoundDirectOpenResult::Opened(opened)) => {
                        Ok(RouteBoundOpenOutcome::Opened { opened })
                    }
                    Err(error) => rolled_back_outcome(error),
                }
            }
            RouteBoundOpenInvocationKind::DurableResolution {
                handoff_id,
                allow_reopen_closed,
                attribution,
            } => {
                match execute_durable_resolution(
                    handoff_id,
                    allow_reopen_closed,
                    attribution,
                    runtime,
                    repository,
                    supervisor,
                )
                .await
                {
                    Ok(outcome) => Ok(outcome),
                    Err(error) => rolled_back_outcome(error),
                }
            }
        }
    }
}
pub(crate) fn rolled_back_outcome(
    error: RouteBoundOpenExecutionError,
) -> Result<RouteBoundOpenOutcome, String> {
    let Some(failure) = error.terminal_failure else {
        return Err(error.message);
    };
    Ok(RouteBoundOpenOutcome::RolledBack {
        blocker: RouteBoundOpenBlocker {
            code: failure.blocker_code,
            message: failure.blocker_message,
        },
        compensation: RouteBoundOpenCompensation {
            state: failure.compensation_state.as_str().to_string(),
            evidence: failure.evidence,
        },
        compatibility_error: failure.compatibility_error,
    })
}
/// Project the same managed-owner result for direct existing-tab selection and
/// queued acquisition. An owner refusal never becomes an embeddable success.
pub(crate) fn managed_remote_view_open_result(response: Value) -> Result<Value, String> {
    if let Some(readback) = response.get("initialOpenReadback") {
        let mut result = readback.clone();
        result["status"] = json!("launch_readback");
        return Ok(result);
    }
    if response.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("browser_session_navigation_failed")
            .to_string());
    }
    let identity = response
        .get("browserSession")
        .ok_or("browser_session_open_identity_missing")?;
    let mut result = identity.clone();
    result["status"] = json!("converging");
    result["operatorVisible"] = json!({
        "state": "pending",
        "reason": "operator_route_join_pending",
    });
    if response["operatorVisible"]["state"] == "ready" {
        result["status"] = json!("opened");
        result["operatorVisible"] = response["operatorVisible"].clone();
    }
    result["navigation"] = response.get("data").cloned().unwrap_or(Value::Null);
    if let Some(proof) = response.get("browserBuildProof") {
        result["browserBuildProof"] = proof.clone();
    }
    if let Some(presentation) = response.get("presentationState") {
        result["presentationState"] = presentation.clone();
    }
    if let Some(error) = response.get("presentationError") {
        result["operatorVisible"]["reason"] = error.clone();
    }
    Ok(result)
}

pub(crate) async fn handle_remote_view_open(
    cmd: &Value,
    state: &mut DaemonState,
    attribution: RouteBoundOpenAttribution,
) -> Result<Value, String> {
    // Configured application pools own placement. Do not require a historical
    // Guacamole route before the ordinary browser/session owner can launch.
    if crate::native::browser_session_remote_view::remote_view_settings_present() {
        if !attribution.authorization.is_authorized() {
            return Err("remote_view_open_authorization_rejected".into());
        }
        let host = state
            .managed_session_host
            .clone()
            .ok_or("browser_session_host_missing")?;
        let mut navigation = cmd.clone();
        navigation["action"] = json!("navigate");
        if cmd["manualSeeding"] == true {
            navigation["manualLogin"] = json!(true);
            navigation["browserBuild"] = json!("cdp_free_headed");
        }

        let name = optional_command_string(cmd, "sessionName")
            .or_else(|| optional_command_string(cmd, "session"))
            .ok_or("browser_session_field_missing:sessionName")?;
        let response = crate::native::browser_session_host::execute_shared_remote_view_open(
            host, name, navigation,
        )
        .await?
        .ok_or("browser_session_managed_open_not_selected")?;
        return managed_remote_view_open_result(response);
    }
    if cmd.get("openRequestId").is_some() {
        return Err("Open replay is available for the Native application pool. Inspect the requested route before continuing.".into());
    }
    let invocation =
        RouteBoundOpenInvocation::direct(RouteBoundDirectOpenRequest::from_compatibility_command(
            cmd.clone(),
            optional_command_string(cmd, "remoteViewHandoffId")
                .or_else(|| optional_command_string(cmd, "serviceJobId")),
            attribution,
        )?);
    let supervisor =
        RouteBoundOpenSupervisor::system_for_command(cmd, state.current_cancellation.clone());
    let repository = DaemonRouteBoundOpenRepository::new()?;
    let mut runtime = DaemonRouteBoundOpenRuntime::new(state);
    RouteBoundOpenCoordinator::open(invocation, &mut runtime, &repository, &supervisor)
        .await?
        .into_compatibility_result()
}

/// Acquire one route-bound, CDP-free manual-seeding browser. The opaque
/// handoff id is server generated when the authenticated ingress did not
/// already bind one to a service job.
pub(crate) async fn handle_service_profile_manual_seeding_acquire(
    cmd: &Value,
    state: &mut DaemonState,
    attribution: RouteBoundOpenAttribution,
) -> Result<Value, String> {
    let profile_id = optional_command_string(cmd, "profileId")
        .or_else(|| optional_command_string(cmd, "runtimeProfile"))
        .ok_or_else(|| "service_profile_manual_seeding_acquire requires profileId".to_string())?;
    let target_service_id = optional_command_string(cmd, "targetServiceId").ok_or_else(|| {
        "service_profile_manual_seeding_acquire requires targetServiceId".to_string()
    })?;
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    if !snapshot.profiles.contains_key(&profile_id) {
        return Err(format!(
            "manual_seeding_profile_not_registered: register managed profile '{profile_id}' before route acquisition"
        ));
    }
    let lifecycle_id = profile_seeding_handoff_id(&profile_id, &target_service_id);
    if let Some(lifecycle) = snapshot.profile_seeding_handoffs.get(&lifecycle_id) {
        let process_is_current = lifecycle.pid.is_some_and(|pid| {
            crate::runtime_profile::runtime_process_assessment(Some(profile_id.as_str()), pid)
                .preserves_evidence()
        });
        if lifecycle.state.blocks_profile_lease() && process_is_current {
            let handoff = snapshot
                .remote_view_handoffs
                .values()
                .filter(|handoff| handoff.profile_id.as_deref() == Some(profile_id.as_str()))
                .max_by(|left, right| left.updated_at.cmp(&right.updated_at));
            return Ok(json!({
                "status": "manual_seeding_in_progress",
                "reused": true,
                "profileId": profile_id,
                "targetServiceId": target_service_id,
                "pid": lifecycle.pid,
                "handoffId": handoff.map(|handoff| handoff.id.as_str()),
                "handoffUrl": handoff.and_then(|handoff| handoff.handoff_url.as_deref()),
                "operatorVisible": {
                    "state": "not_checked",
                    "reason": "reopen_the_existing_opaque_handoff_for_current_visibility",
                },
                "authentication": {
                    "state": "not_probed",
                    "reason": "visibility_is_not_authentication_evidence",
                },
                "nextAction": "reopen_existing_manual_seeding_handoff",
            }));
        }
    }
    let mut command = cmd.clone();
    command["manualSeeding"] = Value::Bool(true);
    if optional_command_string(&command, "sessionName").is_none() {
        command["sessionName"] = Value::String(format!(
            "manual-login-{:x}",
            <sha2::Sha256 as sha2::Digest>::digest(format!("{profile_id}:{target_service_id}"))
        ));
    }

    command["runtimeProfile"] = Value::String(profile_id);
    command["targetServiceId"] = Value::String(target_service_id);
    if optional_command_string(&command, "remoteViewHandoffId").is_none()
        && optional_command_string(&command, "serviceJobId").is_none()
    {
        command["remoteViewHandoffId"] =
            Value::String(format!("manual-seeding-{}", uuid::Uuid::new_v4().simple()));
    }
    handle_remote_view_open(&command, state, attribution).await
}

/// Close the exact detached manual-seeding process, release only the route
/// graph owned by its opaque handoff, and advance the profile lease to the
/// post-close verification boundary. Replays converge when either the process
/// or route was already released by an interrupted first attempt.
pub(crate) async fn handle_service_profile_manual_seeding_close(
    cmd: &Value,
    state: &DaemonState,
) -> Result<Value, String> {
    let profile_id = optional_command_string(cmd, "profileId")
        .or_else(|| optional_command_string(cmd, "runtimeProfile"))
        .ok_or_else(|| "service_profile_manual_seeding_close requires profileId".to_string())?;
    let target_service_id = optional_command_string(cmd, "targetServiceId").ok_or_else(|| {
        "service_profile_manual_seeding_close requires targetServiceId".to_string()
    })?;
    let handoff_id = optional_command_string(cmd, "handoffId")
        .or_else(|| optional_command_string(cmd, "remoteViewHandoffId"))
        .ok_or_else(|| "service_profile_manual_seeding_close requires handoffId".to_string())?;
    let expected_pid = cmd
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .ok_or_else(|| "service_profile_manual_seeding_close requires pid".to_string())?;
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let lifecycle_id = profile_seeding_handoff_id(&profile_id, &target_service_id);
    let lifecycle = snapshot
        .profile_seeding_handoffs
        .get(&lifecycle_id)
        .cloned()
        .ok_or_else(|| format!("manual seeding lifecycle not found: {lifecycle_id}"))?;
    if lifecycle.pid != Some(expected_pid) {
        return Err("manual_seeding_close_pid_mismatch".to_string());
    }
    let handoff = snapshot
        .remote_view_handoffs
        .get(&handoff_id)
        .cloned()
        .ok_or_else(|| format!("manual seeding handoff not found: {handoff_id}"))?;
    if handoff.profile_id.as_deref() != Some(profile_id.as_str()) {
        return Err("manual_seeding_close_profile_mismatch".to_string());
    }
    let route_id = handoff
        .last_route_id
        .clone()
        .ok_or_else(|| "manual_seeding_close_route_missing".to_string())?;

    let before =
        crate::runtime_profile::runtime_process_assessment(Some(profile_id.as_str()), expected_pid);
    let shutdown = if before.preserves_evidence() {
        terminate_runtime_browser(Some(profile_id.clone()), expected_pid).await
    } else {
        BrowserShutdownOutcome::default()
    };
    let after =
        crate::runtime_profile::runtime_process_assessment(Some(profile_id.as_str()), expected_pid);
    if after.preserves_evidence() {
        return Err(format!(
            "manual_seeding_close_process_survived:pid={expected_pid}:reason={}",
            after.reason
        ));
    }

    let route_release = if snapshot
        .remote_view_routes
        .get(&route_id)
        .is_some_and(|route| route.state == "released")
    {
        json!({ "status": "released", "routeId": route_id, "replayed": true })
    } else {
        handle_service_remote_view_route_release(
            &json!({
                "action": "service_remote_view_route_release",
                "routeId": route_id,
                "releaseDisplayAllocation": true,
            }),
            state,
        )
        .await?
    };
    let closed_at = service_remote_view_timestamp();
    let lifecycle = repository.mutate(|service_state| {
        update_profile_seeding_handoff(
            service_state,
            &profile_id,
            ProfileSeedingHandoffUpdate {
                target_service_id: Some(target_service_id.clone()),
                state: Some(ProfileSeedingHandoffState::SeedingClosedUnverified),
                closed_at: Some(closed_at.clone()),
                actor: Some("agent-browser".to_string()),
                note: Some("exact_manual_seeding_browser_closed".to_string()),
                ..ProfileSeedingHandoffUpdate::default()
            },
        )
    })?;
    Ok(json!({
        "closed": true,
        "profileId": profile_id,
        "targetServiceId": target_service_id,
        "handoffId": handoff_id,
        "pid": expected_pid,
        "shutdown": {
            "politeCloseAttempted": shutdown.polite_close_attempted,
            "politeCloseSucceeded": shutdown.polite_close_succeeded,
            "forceKillAttempted": shutdown.force_kill_attempted,
            "forceKillSucceeded": shutdown.force_kill_succeeded,
            "errors": shutdown.errors,
        },
        "routeRelease": route_release,
        "lifecycle": lifecycle,
        "attachableRelaunch": {
            "action": "service_profile_acquire",
            "profileId": profile_id,
            "targetServiceIds": [target_service_id],
        },
        "authenticationProbe": {
            "action": "service_profile_freshness_update",
            "state": "separate_required_probe",
            "visibilityAcceptedAsAuthentication": false,
        },
    }))
}
pub(crate) async fn handle_service_remote_view_handoff_resolve(
    cmd: &Value,
    state: &mut DaemonState,
    mut attribution: RouteBoundOpenAttribution,
) -> Result<Value, String> {
    if let Some(host) = state.managed_session_host.clone() {
        if let Some(data) =
            crate::native::browser_session_host::resolve_shared_handoff_command(host, cmd.clone())
                .await?
        {
            return Ok(data);
        }
    }
    let handoff_id = optional_command_or_params_string(cmd, "handoffId")
        .or_else(|| optional_command_or_params_string(cmd, "remoteViewHandoffId"))
        .ok_or_else(|| "service_remote_view_handoff_resolve requires handoffId".to_string())?;
    let allow_reopen_closed =
        optional_command_or_params_bool(cmd, "allowReopenClosed").unwrap_or(false);
    if attribution.dashboard_deployment_generation.is_none() {
        attribution.dashboard_deployment_generation =
            crate::dashboard_ingress::selected_dashboard_generation().ok();
    }
    let invocation =
        RouteBoundOpenInvocation::durable_resolution(handoff_id, allow_reopen_closed, attribution)?;
    let supervisor =
        RouteBoundOpenSupervisor::system_for_command(cmd, state.current_cancellation.clone());
    let repository = DaemonRouteBoundOpenRepository::new()?;
    let mut runtime = DaemonRouteBoundOpenRuntime::new(state);
    RouteBoundOpenCoordinator::open(invocation, &mut runtime, &repository, &supervisor)
        .await?
        .into_compatibility_result()
}
pub(crate) enum RouteBoundDirectOpenResult {
    Planned(RouteBoundOpenDocument),
    Opened(RouteBoundOpenDocument),
}

// This internal boundary carries the complete rollback evidence on its error path.
#[allow(clippy::result_large_err)]
pub(crate) async fn execute_direct_open<R: RouteBoundOpenRuntime, P: RouteBoundOpenRepository>(
    request: RouteBoundDirectOpenRequest,
    runtime: &mut R,
    repository: &P,
    supervisor: &RouteBoundOpenSupervisor,
) -> Result<RouteBoundDirectOpenResult, RouteBoundOpenExecutionError> {
    let mut cmd = request.command();
    let mut intent = request.intent;
    let handoff_id = request.handoff_id;
    let prefer_existing_browser = request.prefer_existing_browser;
    let retained_handoff = request.retained_handoff;
    let require_retained_browser = request.require_retained_browser;
    let manual_seeding = request.manual_seeding;
    let dashboard_deployment_generation = request.dashboard_deployment_generation;
    let mut initial_browser = supervisor
        .forward("observe_browser", runtime.observe_browser())
        .await?;
    // Routed owner sessions may change after a proven runtime transfer. Keep
    // the original row for the publication fence and use the routed session
    // only to verify current browser effects.
    let mut effect_handoff = retained_handoff.clone();
    if let Some(handoff) = effect_handoff.as_mut() {
        handoff.session_name.clone_from(&intent.session_name);
    }
    if require_retained_browser && !initial_browser.browser_present {
        let source_session = effect_handoff
            .as_ref()
            .and_then(|handoff| handoff.session_name.clone())
            .ok_or_else(|| {
                RouteBoundRuntimeIssue::EffectFailed {
                    operation: "adopt_retained_browser",
                    message: "durable_handoff_session_missing: retained browser adoption requires the original daemon lane".to_string(),
                }
            })?;
        let logical_browser_id = retained_handoff
            .as_ref()
            .and_then(|handoff| handoff.browser_id.clone())
            .ok_or_else(|| RouteBoundRuntimeIssue::EffectFailed {
                operation: "adopt_retained_browser",
                message: "durable_handoff_browser_missing: retained browser adoption requires the original logical browser identity".to_string(),
            })?;
        initial_browser = supervisor
            .forward(
                "adopt_retained_browser",
                runtime.adopt_retained_browser(AdoptRetainedBrowserRequest {
                    handoff_id: retained_handoff
                        .as_ref()
                        .expect("validated retained handoff")
                        .id
                        .clone(),
                    source_session,
                    logical_browser_id,
                }),
            )
            .await?;
    }
    if require_retained_browser {
        let handoff =
            effect_handoff
                .as_ref()
                .ok_or_else(|| RouteBoundRuntimeIssue::EffectFailed {
                    operation: "validate_retained_browser",
                    message:
                        "durable_handoff_identity_missing: retained browser identity is required"
                            .to_string(),
                })?;
        if !durable_handoff_observation_matches(&initial_browser, handoff) {
            return Err(RouteBoundRuntimeIssue::EffectFailed {
                operation: "validate_retained_browser",
                message: "durable_handoff_target_unavailable: the exact retained browser target is not attached"
                    .to_string(),
            }
            .into());
        }
    }
    let browser_id = intent
        .browser_id
        .clone()
        .unwrap_or_else(|| initial_browser.browser_id.clone());
    let session_id = intent
        .session_name
        .clone()
        .unwrap_or_else(|| initial_browser.session_id.clone());
    if manual_seeding && initial_browser.browser_present {
        return Err(RouteBoundRuntimeIssue::EffectFailed {
            operation: "validate_manual_seeding_lane",
            message: "manual_seeding_requires_idle_daemon_lane: close or choose an idle authenticated daemon lane before reserving presentation capacity".to_string(),
        }
        .into());
    }
    let mut service_state = supervisor
        .forward(
            "repository_load_snapshot",
            repository.snapshot(supervisor.forward_repository_lock_timeout()),
        )
        .await?;
    let reuse_durable_browser = prefer_existing_browser
        && remote_view_open_should_reuse_current_browser_for_durable_resolution(
            &initial_browser,
            &intent,
            &browser_id,
            &session_id,
            &service_state,
        );
    let retained_owner = if require_retained_browser {
        let (owner, process) =
            current_handoff_process_owner(&service_state, &browser_id, &session_id)
                .filter(|(_, process)| {
                    reuse_durable_browser
                        && initial_browser.browser_pid == Some(process.pid)
                        && runtime.retained_process_is_live(process)
                })
                .ok_or_else(|| {
                    RouteBoundRuntimeIssue::EffectFailed {
            operation: "validate_retained_browser",
            message: "durable_handoff_owner_unverified: the current process and owner do not match"
                .into(),
        }
                })?;
        Some((owner.clone(), process.clone()))
    } else {
        None
    };
    if let Some(handoff) = retained_handoff.as_ref() {
        require_current_handoff(&service_state, handoff)?;
    }
    if require_retained_browser && dashboard_deployment_generation.is_none() {
        return Err("durable_handoff_proof_incomplete: dashboard generation is unverified".into());
    }
    if reuse_durable_browser {
        if let Some(retained_handoff) = effect_handoff.as_ref() {
            if apply_available_retained_remote_view_route(
                &service_state,
                retained_handoff,
                &mut cmd,
            ) {
                // Acquisition consumes the parsed intent, not the command. Keep
                // both aligned after selecting the proven retained display.
                intent = normalize_remote_view_open_intent(&cmd)?;
            }
        }
    }
    let dry_run = request.dry_run;
    let managed_one_time_profile = supervisor
        .forward(
            "repository_managed_one_time_profile",
            repository.execute(
                "repository_managed_one_time_profile",
                supervisor.forward_repository_lock_timeout(),
                |repository| {
                    remote_view_open_ensure_managed_one_time_profile(
                        repository,
                        &mut service_state,
                        &mut intent,
                        dry_run,
                    )
                },
            ),
        )
        .await?;
    let effective_cmd = remote_view_open_command_with_effective_intent(&cmd, &intent);
    let inline_route_pool_entries = inline_route_pool_entries_from_command(&effective_cmd)?;
    let inline_route_pool_entry = inline_route_pool_entry_from_command(&effective_cmd)?;
    for entry in &inline_route_pool_entries {
        service_state
            .route_pool
            .insert(entry.id.clone(), entry.clone());
    }
    if let Some(entry) = inline_route_pool_entry.as_ref() {
        service_state
            .route_pool
            .insert(entry.id.clone(), entry.clone());
    }
    let acquisition_plan = service_remote_view_acquisition_plan_from_state(
        &effective_cmd,
        &service_state,
        &intent,
        inline_route_pool_entry.as_ref(),
        &browser_id,
        &session_id,
    )?;
    let RouteBoundHandoffPlan {
        mut route_binding,
        launch_command,
        tab_command,
        checkout_command,
    } = route_bound_handoff_plan(&effective_cmd, &acquisition_plan, &browser_id, &session_id);
    let expected_presentation_url = (!require_retained_browser)
        .then(|| tab_command.get("url").and_then(Value::as_str))
        .flatten();
    let one_time_profile_warning =
        remote_view_open_one_time_profile_warning(&intent, &service_state);
    if dry_run {
        let operator_visible = route_bound_handoff_operator_visible(
            &route_binding,
            &browser_id,
            &session_id,
            None,
            None,
            expected_presentation_url,
        );
        let mut planned =
            planned_route_bound_handoff_response(RouteBoundHandoffPlannedResponseInput {
                intent: &intent,
                route_binding: &route_binding,
                acquisition_plan: &acquisition_plan,
                browser_id: &browser_id,
                session_name: &session_id,
                managed_one_time_profile: &managed_one_time_profile,
                one_time_profile_warning: &one_time_profile_warning,
                operator_visible: &operator_visible,
                launch_command: &launch_command,
                tab_command: &tab_command,
                checkout_command: &checkout_command,
            });
        if manual_seeding {
            planned["lifecycleState"] = Value::String("manual_seeding".to_string());
            planned["cdpAttachmentAllowed"] = Value::Bool(false);
            planned["launchCommand"]["action"] = Value::String("cdp_free_launch".to_string());
        }
        return Ok(RouteBoundDirectOpenResult::Planned(
            RouteBoundOpenDocument::from_compatibility(planned)?,
        ));
    }
    supervisor
        .forward(
            "repository_persist_route_pool",
            repository.execute(
                "repository_persist_route_pool",
                supervisor.forward_repository_lock_timeout(),
                |repository| {
                    remote_view_open_persist_request_route_pool(
                        repository,
                        &inline_route_pool_entries,
                    )
                },
            ),
        )
        .await?;
    let observed_at = service_remote_view_timestamp();
    let acquisition_lease = supervisor
        .forward(
            "repository_reserve_acquisition",
            repository.execute(
                "repository_reserve_acquisition",
                supervisor.forward_repository_lock_timeout(),
                |repository| {
                    begin_route_bound_handoff_plan_acquisition(
                        repository,
                        inline_route_pool_entry.as_ref(),
                        &acquisition_plan,
                        &browser_id,
                        &session_id,
                        &observed_at,
                    )
                },
            ),
        )
        .await?;
    let display_access_grant = match supervisor
        .forward(
            "ensure_display_access",
            runtime.ensure_display_access(DisplayAccessRequest {
                binding: route_binding.clone(),
            }),
        )
        .await
    {
        Ok(grant) => grant,
        Err(error) => {
            let error_message = error.compatibility_message().to_string();
            let cleanup = route_bound_handoff_pre_launch_failure_cleanup("display_access_failed");
            let observed_at = service_remote_view_timestamp();
            let failure = supervisor
                .compensate(
                    "repository_display_access_failure",
                    repository.execute(
                        "repository_display_access_failure",
                        supervisor.compensation_repository_lock_timeout(),
                        |repository| {
                            route_bound_handoff_immediate_failure(
                                repository,
                                RouteBoundHandoffImmediateFailureInput {
                                    lease: &acquisition_lease,
                                    phase: "display_access_failed",
                                    error: &error_message,
                                    cleanup: &cleanup,
                                    observed_at: &observed_at,
                                },
                            )
                        },
                    ),
                )
                .await?;
            return Err(route_bound_execution_error_with_cleanup(
                error,
                "display_access_failed",
                failure.rollback,
                &failure.summary,
            ));
        }
    }
    .into_value();
    let reused_current_browser = !manual_seeding
        && (remote_view_open_should_reuse_current_browser(
            &acquisition_plan,
            &initial_browser,
            &browser_id,
            &session_id,
        ) || reuse_durable_browser);
    let launch = if reused_current_browser {
        route_bound_handoff_reused_browser_launch_result(&route_binding, &browser_id, &session_id)
    } else {
        let effective_launch_command = remote_view_open_runtime_attach_launch_command(
            &launch_command,
            &initial_browser,
            &intent,
        );
        let launch_future = if manual_seeding {
            runtime.launch_cdp_free_browser(LaunchBrowserRequest {
                command: LaunchBrowserCommand::from_compatibility(launch_command.clone())?,
            })
        } else {
            runtime.launch_browser(LaunchBrowserRequest {
                command: LaunchBrowserCommand::from_compatibility(effective_launch_command)?,
            })
        };
        match supervisor
            .forward(
                if manual_seeding {
                    "launch_cdp_free_browser"
                } else {
                    "launch_browser"
                },
                launch_future,
            )
            .await
        {
            Ok(launch) => launch.into_value(),
            Err(error) => {
                let error_message = error.compatibility_message().to_string();
                let cleanup = route_bound_handoff_launch_failure_cleanup("browser_launch_failed");
                let observed_at = service_remote_view_timestamp();
                let failure = supervisor
                    .compensate(
                        "repository_browser_launch_failure",
                        repository.execute(
                            "repository_browser_launch_failure",
                            supervisor.compensation_repository_lock_timeout(),
                            |repository| {
                                route_bound_handoff_immediate_failure(
                                    repository,
                                    RouteBoundHandoffImmediateFailureInput {
                                        lease: &acquisition_lease,
                                        phase: "browser_launch_failed",
                                        error: &error_message,
                                        cleanup: &cleanup,
                                        observed_at: &observed_at,
                                    },
                                )
                            },
                        ),
                    )
                    .await?;
                return Err(route_bound_execution_error_with_cleanup(
                    error,
                    "browser_launch_failed",
                    failure.rollback,
                    &failure.summary,
                ));
            }
        }
    };
    let launched_browser_pid = initial_browser.browser_pid.or_else(|| {
        launch
            .get("browserPid")
            .or_else(|| launch.get("pid"))
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
    });
    if manual_seeding {
        let profile_id = intent
            .runtime_profile
            .as_deref()
            .or(intent.profile.as_deref())
            .ok_or_else(|| RouteBoundRuntimeIssue::EffectFailed {
                operation: "record_manual_seeding_lifecycle",
                message: "manual_seeding_profile_identity_missing".to_string(),
            })?;
        let target_service_id =
            optional_command_string(&cmd, "targetServiceId").ok_or_else(|| {
                RouteBoundRuntimeIssue::EffectFailed {
                    operation: "record_manual_seeding_lifecycle",
                    message: "manual_seeding_target_service_missing".to_string(),
                }
            })?;
        let browser_pid =
            launched_browser_pid.ok_or_else(|| RouteBoundRuntimeIssue::EffectFailed {
                operation: "record_manual_seeding_lifecycle",
                message: "manual_seeding_process_identity_missing".to_string(),
            })?;
        if let Err(error) = supervisor
            .forward(
                "repository_record_manual_seeding_lifecycle",
                repository.execute(
                    "repository_record_manual_seeding_lifecycle",
                    supervisor.forward_repository_lock_timeout(),
                    |repository| {
                        repository.mutate(|state| {
                            record_profile_seeding_handoff_launch(
                                state,
                                profile_id,
                                &target_service_id,
                                browser_pid,
                                Some("agent-browser".to_string()),
                                Some("route_bound_cdp_free_manual_seeding".to_string()),
                            )
                        })
                    },
                ),
            )
            .await
        {
            let error_message = error.compatibility_message().to_string();
            let failure_context = route_bound_handoff_launch_failure_cleanup(
                "manual_seeding_lifecycle_persist_failed",
            );
            let failure = remote_view_open_rollback_failure_after_cleanup(
                runtime,
                supervisor,
                RemoteViewOpenFailureCleanupInput {
                    repository,
                    lease: &acquisition_lease,
                    phase: "manual_seeding_lifecycle_persist_failed",
                    error: &error_message,
                    rollback_cleanup: &failure_context,
                    launch: &launch,
                    tab: None,
                },
            )
            .await?;
            return Err(route_bound_execution_error_with_cleanup(
                error,
                "manual_seeding_lifecycle_persist_failed",
                failure.rollback,
                &failure.summary,
            ));
        }
    }
    let tab = if manual_seeding {
        json!({
            "mode": "manual_seeding",
            "url": intent.url,
            "profileId": intent.runtime_profile.as_ref().or(intent.profile.as_ref()),
            "cdpAttached": false,
        })
    } else {
        match route_bound_open_acquire_target(
            &tab_command,
            runtime,
            supervisor,
            &service_state,
            &browser_id,
            &session_id,
            reused_current_browser,
        )
        .await
        {
            Ok(tab) => tab,
            Err(error) => {
                let error_message = error.compatibility_message().to_string();
                let failure_context = route_bound_handoff_tab_open_failure();
                let failure = remote_view_open_rollback_failure_after_cleanup(
                    runtime,
                    supervisor,
                    RemoteViewOpenFailureCleanupInput {
                        repository,
                        lease: &acquisition_lease,
                        phase: failure_context.phase,
                        error: &error_message,
                        rollback_cleanup: &failure_context.cleanup,
                        launch: &launch,
                        tab: None,
                    },
                )
                .await?;
                return Err(route_bound_execution_error_with_cleanup(
                    error,
                    failure_context.phase,
                    failure.rollback,
                    &failure.summary,
                ));
            }
        }
    };
    let focus = if manual_seeding {
        match supervisor
            .forward(
                "stage_visible_window",
                runtime.stage_visible_window(StageVisibleWindowRequest {
                    binding: route_binding.clone(),
                    browser_pid: launched_browser_pid,
                }),
            )
            .await
        {
            Ok(staging) => staging.into_value(),
            Err(error) => {
                let error_message = error.compatibility_message().to_string();
                let failure_context = route_bound_handoff_presentation_stage_failure();
                let failure = remote_view_open_rollback_failure_after_cleanup(
                    runtime,
                    supervisor,
                    RemoteViewOpenFailureCleanupInput {
                        repository,
                        lease: &acquisition_lease,
                        phase: failure_context.phase,
                        error: &error_message,
                        rollback_cleanup: &failure_context.cleanup,
                        launch: &launch,
                        tab: Some(&tab),
                    },
                )
                .await?;
                return Err(route_bound_execution_error_with_cleanup(
                    error,
                    failure_context.phase,
                    failure.rollback,
                    &failure.summary,
                ));
            }
        }
    } else {
        let focus_command = route_bound_handoff_focus_command(&cmd, &tab, &session_id);
        match supervisor
            .forward(
                "focus_target",
                runtime.focus_target(FocusTargetRequest {
                    command: FocusTargetCommand::from_compatibility(focus_command)?,
                }),
            )
            .await
        {
            Ok(focus) => focus.into_value(),
            Err(error) => {
                let error_message = error.compatibility_message().to_string();
                let failure_context = route_bound_handoff_focus_failure();
                let failure = remote_view_open_rollback_failure_after_cleanup(
                    runtime,
                    supervisor,
                    RemoteViewOpenFailureCleanupInput {
                        repository,
                        lease: &acquisition_lease,
                        phase: failure_context.phase,
                        error: &error_message,
                        rollback_cleanup: &failure_context.cleanup,
                        launch: &launch,
                        tab: Some(&tab),
                    },
                )
                .await?;
                return Err(route_bound_execution_error_with_cleanup(
                    error,
                    failure_context.phase,
                    failure.rollback,
                    &failure.summary,
                ));
            }
        }
    };
    let visible_window_proof = match supervisor
        .forward(
            "observe_visible_window",
            runtime.observe_visible_window(VisibleWindowRequest {
                binding: route_binding.clone(),
                browser_pid: launched_browser_pid,
            }),
        )
        .await
    {
        Ok(proof) => proof.into_value(),
        Err(error) => {
            let error_message = error.compatibility_message().to_string();
            let failure_context = route_bound_handoff_visible_window_proof_failure();
            let failure = remote_view_open_rollback_failure_after_cleanup(
                runtime,
                supervisor,
                RemoteViewOpenFailureCleanupInput {
                    repository,
                    lease: &acquisition_lease,
                    phase: failure_context.phase,
                    error: &error_message,
                    rollback_cleanup: &failure_context.cleanup,
                    launch: &launch,
                    tab: Some(&tab),
                },
            )
            .await?;
            return Err(route_bound_execution_error_with_cleanup(
                error,
                failure_context.phase,
                failure.rollback,
                &failure.summary,
            ));
        }
    };
    let operator_access = supervisor
        .forward(
            "observe_operator_access",
            runtime.observe_operator_access(OperatorAccessRequest {
                binding: route_binding.clone(),
            }),
        )
        .await?;
    route_binding = route_binding_with_operator_access(
        route_binding,
        operator_access.map(OperatorAccessResult::into_value),
    );
    let operator_visible = if manual_seeding {
        route_bound_manual_seeding_operator_visible(
            &route_binding,
            &browser_id,
            &session_id,
            launched_browser_pid,
            Some(&visible_window_proof),
        )
    } else {
        route_bound_handoff_operator_visible(
            &route_binding,
            &browser_id,
            &session_id,
            Some(&visible_window_proof),
            Some(&tab),
            expected_presentation_url,
        )
    };
    if let Some(handoff_failure) = route_bound_handoff_operator_visible_failure_if_not_ready(
        &route_binding,
        &browser_id,
        &session_id,
        &operator_visible,
        Some(&tab),
        expected_presentation_url,
    ) {
        let failure = remote_view_open_rollback_failure_after_cleanup(
            runtime,
            supervisor,
            RemoteViewOpenFailureCleanupInput {
                repository,
                lease: &acquisition_lease,
                phase: "proof_failed",
                error: &handoff_failure.error,
                rollback_cleanup: &handoff_failure.cleanup,
                launch: &launch,
                tab: Some(&tab),
            },
        )
        .await?;
        return Err(route_bound_message_error_with_cleanup(
            "proof_failed",
            handoff_failure.error,
            failure.rollback,
            &failure.summary,
        ));
    }
    let checkout_command = route_bound_handoff_checkout_command_with_visible_window_proof(
        &checkout_command,
        &visible_window_proof,
    );
    let checkout = match supervisor
        .forward(
            "checkout_route",
            runtime.checkout_route(CheckoutRouteRequest {
                command: CheckoutRouteCommand::from_compatibility(checkout_command.clone())?,
            }),
        )
        .await
    {
        Ok(checkout) => checkout.into_value(),
        Err(error) => {
            let error_message = error.compatibility_message().to_string();
            let failure_context = route_bound_handoff_checkout_failure();
            let failure = remote_view_open_rollback_failure_after_cleanup(
                runtime,
                supervisor,
                RemoteViewOpenFailureCleanupInput {
                    repository,
                    lease: &acquisition_lease,
                    phase: failure_context.phase,
                    error: &error_message,
                    rollback_cleanup: &failure_context.cleanup,
                    launch: &launch,
                    tab: Some(&tab),
                },
            )
            .await?;
            return Err(route_bound_execution_error_with_cleanup(
                error,
                failure_context.phase,
                failure.rollback,
                &failure.summary,
            ));
        }
    };
    let mut final_visible_window_proof = visible_window_proof.clone();
    let mut final_operator_access = route_binding
        .readiness
        .as_ref()
        .and_then(|readiness| readiness.get("operatorAccess"))
        .cloned();
    if let (Some(handoff), Some((_, process))) = (&effect_handoff, &retained_owner) {
        let final_binding = final_route_bound_handoff_route_binding(&route_binding, &checkout);
        final_operator_access = Some(
            supervisor
                .forward(
                    "observe_final_operator_access",
                    runtime.observe_operator_access(OperatorAccessRequest {
                        binding: final_binding.clone(),
                    }),
                )
                .await
                .ok()
                .flatten()
                .map(OperatorAccessResult::into_value)
                .unwrap_or_else(|| json!({"state": "not_checked"})),
        );
        final_visible_window_proof = supervisor
            .forward(
                "observe_final_visible_window",
                runtime.observe_visible_window(VisibleWindowRequest {
                    binding: final_binding,
                    browser_pid: Some(process.pid),
                }),
            )
            .await
            .map(VisibleWindowResult::into_value)
            .unwrap_or_else(|_| json!({"state": "not_checked"}));
        let target_still_current = supervisor
            .forward("observe_final_retained_target", runtime.refresh_targets())
            .await
            .is_ok_and(|observation| {
                durable_handoff_observation_matches(&observation, handoff)
                    && observation.browser_pid == Some(process.pid)
                    && observation.active_target_id.as_deref() == handoff.target_id.as_deref()
            })
            && runtime.retained_process_is_live(process);
        if !target_still_current {
            final_visible_window_proof = json!({"state": "retained_target_unverified"});
        }
    }
    let post_checkout = route_bound_handoff_post_checkout_proof(
        RouteBoundHandoffPostCheckoutProofInput {
            planned_route_binding: &route_binding,
            checkout: &checkout,
            browser_id: &browser_id,
            session_name: &session_id,
            pre_checkout_operator_visible: &operator_visible,
            tab: (!manual_seeding).then_some(&tab),
            expected_url: expected_presentation_url,
        },
        |final_route_binding| {
            let final_route_binding = route_binding_with_operator_access(
                final_route_binding.clone(),
                final_operator_access,
            );
            if manual_seeding {
                route_bound_manual_seeding_operator_visible(
                    &final_route_binding,
                    &browser_id,
                    &session_id,
                    launched_browser_pid,
                    Some(&final_visible_window_proof),
                )
            } else {
                route_bound_handoff_operator_visible(
                    &final_route_binding,
                    &browser_id,
                    &session_id,
                    Some(&final_visible_window_proof),
                    Some(&tab),
                    expected_presentation_url,
                )
            }
        },
    );
    if let Some(handoff_failure) = post_checkout.failure.as_ref() {
        let failure = remote_view_open_rollback_failure_after_cleanup(
            runtime,
            supervisor,
            RemoteViewOpenFailureCleanupInput {
                repository,
                lease: &acquisition_lease,
                phase: "final_proof_failed",
                error: &handoff_failure.error,
                rollback_cleanup: &handoff_failure.cleanup,
                launch: &launch,
                tab: Some(&tab),
            },
        )
        .await?;
        return Err(route_bound_message_error_with_cleanup(
            "final_proof_failed",
            handoff_failure.error.clone(),
            failure.rollback,
            &failure.summary,
        ));
    }
    let observed_at = service_remote_view_timestamp();
    let opened = supervisor
        .forward(
            "repository_finalize_open",
            repository.execute(
                "repository_finalize_open",
                supervisor.forward_repository_lock_timeout(),
                |repository| {
                    complete_route_bound_handoff_open(CompleteRouteBoundHandoffOpenInput {
                        handoff_id: handoff_id.as_deref(),
                        retained_handoff: retained_handoff.as_ref(),
                        retained_owner: retained_owner.as_ref().map(|(owner, _)| owner),
                        intent: &intent,
                        planned_route_binding: &route_binding,
                        acquisition_plan: &acquisition_plan,
                        repository,
                        lease: &acquisition_lease,
                        observed_at: &observed_at,
                        browser_id: &browser_id,
                        session_name: &session_id,
                        managed_one_time_profile: &managed_one_time_profile,
                        one_time_profile_warning: &one_time_profile_warning,
                        final_operator_visible: &post_checkout.final_operator_visible,
                        pre_checkout_operator_visible: &operator_visible,
                        launch_command: &launch_command,
                        launch: &launch,
                        tab: &tab,
                        focus: &focus,
                        checkout: &checkout,
                        display_access_grant: &display_access_grant,
                        reused_current_browser,
                        visible_window_proof: &final_visible_window_proof,
                        dashboard_deployment_generation: dashboard_deployment_generation.as_deref(),
                    })
                },
            ),
        )
        .await?;
    let mut opened = opened;
    if manual_seeding {
        opened["lifecycleState"] = Value::String("manual_seeding".to_string());
        opened["cdpAttachmentAllowed"] = Value::Bool(false);
        opened["authentication"] = json!({
            "state": "not_probed",
            "reason": "visibility_is_not_authentication_evidence",
        });
        opened["nextAction"] = Value::String(
            "complete_sign_in_close_exact_browser_then_probe_authentication".to_string(),
        );
    }
    Ok(RouteBoundDirectOpenResult::Opened(
        RouteBoundOpenDocument::from_compatibility(opened)?,
    ))
}
/// Resolve an opaque remote-view handoff by adopting the exact retained browser
/// and reacquiring presentation without navigation or provider substitution.
// This internal boundary carries the complete rollback evidence on its error path.
#[allow(clippy::result_large_err)]
pub(crate) async fn execute_durable_resolution<
    R: RouteBoundOpenRuntime,
    P: RouteBoundOpenRepository,
>(
    handoff_id: String,
    allow_reopen_closed: bool,
    attribution: RouteBoundOpenAttribution,
    runtime: &mut R,
    repository: &P,
    supervisor: &RouteBoundOpenSupervisor,
) -> Result<RouteBoundOpenOutcome, RouteBoundOpenExecutionError> {
    let service_state = supervisor
        .forward(
            "repository_load_handoff_snapshot",
            repository.snapshot(supervisor.forward_repository_lock_timeout()),
        )
        .await?;
    let Some(handoff) = service_state.remote_view_handoffs.get(&handoff_id).cloned() else {
        return Ok(durable_resolution_not_found(&handoff_id)?);
    };
    let service_state = &service_state;
    if !allow_reopen_closed && remote_view_handoff_was_explicitly_closed(service_state, &handoff) {
        return Ok(RouteBoundOpenOutcome::ExplicitlyClosed {
            result: RouteBoundOpenDocument::from_compatibility(json!(
            { "status" : "closed", "resolved" : false, "reopenRequired" : true,
            "handoffId" : handoff.id, "handoffUrl" : handoff.handoff_url, "browserId"
            : handoff.browser_id, "sessionName" : handoff.session_name, "tabId" :
            handoff.tab_id, "targetId" : handoff.target_id, "presentationReceipt":
            handoff.presentation_receipt, "operatorVisible": {"state": "not_ready", "reason": "target_closed"},
            "viewStreamProvider" :
            handoff.view_stream_provider, "controlInput" : handoff.control_input,
            "message" :
            "The retained tab was deliberately closed. Reopen requires an explicit operator action.",
            }
            ))?,
        });
    }
    let service_job_id = attribution
        .service_job_id
        .clone()
        .unwrap_or_else(|| format!("resolve:{}", handoff.id));
    let required_dashboard_generation = attribution.dashboard_deployment_generation.clone();
    let previous_presentation_generation = handoff
        .presentation_receipt
        .as_ref()
        .map(|receipt| receipt.generation)
        .unwrap_or(0);
    let mut effective_handoff = handoff.clone();
    if let Some(owner_session) =
        remote_view_handoff_ready_owner_session(service_state, &effective_handoff)
    {
        effective_handoff.session_name = Some(owner_session);
    }
    let mut resolution_command = remote_view_handoff_resolution_command(
        &effective_handoff,
        &service_job_id,
        allow_reopen_closed,
    )?;
    apply_retained_remote_view_route(service_state, &effective_handoff, &mut resolution_command);
    let mut direct_request = RouteBoundDirectOpenRequest::from_compatibility_command(
        resolution_command,
        Some(handoff.id.clone()),
        attribution,
    )?
    .prefer_existing_browser(handoff.clone());
    if !allow_reopen_closed {
        direct_request = direct_request.require_retained_browser();
    }
    let opened = match execute_direct_open(direct_request, runtime, repository, supervisor).await {
        Ok(RouteBoundDirectOpenResult::Planned(plan)) => {
            return Ok(RouteBoundOpenOutcome::Planned { plan });
        }
        Ok(RouteBoundDirectOpenResult::Opened(opened)) => opened.into_value(),
        // Explicit owner and identity refusals need inspection, not automatic
        // convergence. Preserve the cause for Service recourse and journaling;
        // the classifier retains uncertainty when CDP attachment already began.
        Err(error)
            if matches!(
                error.runtime_issue.as_ref(),
                Some(RouteBoundRuntimeIssue::EffectFailed {
                    operation: "adopt_retained_browser",
                    message,
                }) if message.split_once(':').is_some_and(|(code, _)| matches!(code,
                    "runtime_handoff_orphan_browser_hint_mismatch"
                    | "runtime_handoff_orphan_owner_present"
                    | "service_tab_recovery_owner_missing"
                    | "service_tab_recovery_identity_mismatch"
                    | "service_tab_recovery_process_unproven"
                    | "service_tab_recovery_endpoint_unproven"
                    | "service_tab_recovery_target_missing"
                    | "service_tab_recovery_attach_failed"
                    | "runtime_owner_generation_stale"
                    | "runtime_owner_observation_only"
                ))
            ) =>
        {
            return Err(error);
        }
        Err(error)
            if error.runtime_issue.as_ref().is_some_and(|issue| {
                matches!(
                    issue,
                    RouteBoundRuntimeIssue::EffectFailed {
                        operation: "adopt_retained_browser" | "validate_retained_browser",
                        ..
                    }
                )
            }) =>
        {
            let reason = if error
                .message
                .starts_with("durable_handoff_owner_unverified:")
            {
                "retained_owner_unverified"
            } else {
                "retained_target_unverified"
            };
            return Ok(durable_resolution_converging(
                &handoff,
                reason,
                &error.message,
            )?);
        }
        Err(error) if error.message.starts_with("durable_handoff_deleted:") => {
            return Ok(durable_resolution_not_found(&handoff_id)?);
        }
        Err(error)
            if error.message.starts_with("durable_handoff_changed:")
                || error.message.starts_with("durable_handoff_owner_changed:")
                || error
                    .message
                    .starts_with("durable_handoff_proof_incomplete:") =>
        {
            return Ok(durable_resolution_converging(
                &handoff,
                "presentation_unverified",
                &error.message,
            )?);
        }
        Err(error) => return Err(error),
    };
    let presentation_state = supervisor
        .forward(
            "repository_load_presentation_receipt",
            repository.snapshot(supervisor.forward_repository_lock_timeout()),
        )
        .await?;
    let Some(resolved_handoff) = presentation_state.remote_view_handoffs.get(&handoff.id) else {
        return Ok(durable_resolution_not_found(&handoff_id)?);
    };
    let presentation = resolved_handoff.presentation_receipt.clone();
    let presentation_matches = presentation.as_ref().is_some_and(|receipt| {
        let owner_matches_receipt = |owner: &crate::runtime_owner_transfer::ProfileOwner| {
            owner.state == ProfileOwnerState::Ready
                && owner.daemon_session_route
                    == effective_handoff
                        .session_name
                        .as_deref()
                        .unwrap_or_default()
                && Some(owner.owner_generation) == receipt.daemon_owner_generation
                && receipt.process_instance_digest.as_deref()
                    == Some(owner.process_instance_digest.as_str())
                && runtime_owner_controls_browser(
                    &presentation_state,
                    owner,
                    &receipt.logical_browser_id,
                )
        };
        let owner_matches = if allow_reopen_closed {
            presentation_state
                .runtime_owner_registry
                .owners()
                .values()
                .any(owner_matches_receipt)
        } else {
            current_handoff_process_owner(
                &presentation_state,
                &receipt.logical_browser_id,
                effective_handoff
                    .session_name
                    .as_deref()
                    .unwrap_or_default(),
            )
            .is_some_and(|(owner, process)| {
                owner_matches_receipt(owner)
                    && runtime.retained_process_is_live(process)
                    && !remote_view_handoff_was_explicitly_closed(
                        &presentation_state,
                        resolved_handoff,
                    )
            })
        };
        owner_matches
            && current_handoff_presentation_route_matches(
                &presentation_state,
                receipt,
                resolved_handoff.session_name.as_deref(),
            )
            && receipt.state == "ready"
            && receipt.generation > previous_presentation_generation
            && required_dashboard_generation.as_deref()
                == Some(receipt.dashboard_deployment_generation.as_str())
            && Some(receipt.logical_browser_id.as_str()) == handoff.browser_id.as_deref()
            && (allow_reopen_closed
                || Some(receipt.target_id.as_str()) == handoff.target_id.as_deref())
            && Some(receipt.required_stream_provider) == handoff.view_stream_provider
            && receipt.observed_stream_provider == receipt.required_stream_provider
            && opened["operatorVisible"]["state"] == "ready"
            && opened["operatorVisible"]["routeId"] == receipt.route_id
            && opened["operatorVisible"]["displayAllocationId"] == receipt.display_allocation_id
            && opened["operatorVisible"]["target"]["targetId"] == receipt.target_id
    });
    if !presentation_matches {
        return Ok(durable_resolution_converging(
            resolved_handoff,
            "presentation_unverified",
            "The retained browser is attached, but its authenticated presentation generation is still converging.",
        )?);
    }
    let presentation_generation = presentation
        .as_ref()
        .map(|receipt| receipt.generation)
        .unwrap_or(0);
    let presentation_target_id = presentation
        .as_ref()
        .map(|receipt| receipt.target_id.clone())
        .or_else(|| handoff.target_id.clone());
    let (resolved_tab_id, resolved_target_id) = durable_resolution_response_identity(
        &opened,
        Some(resolved_handoff),
        presentation_target_id.as_deref(),
    );
    let opened = RouteBoundOpenDocument::from_compatibility(json!(
        { "status" : "ready", "resolved" : true, "reopenedClosedTab" :
        allow_reopen_closed, "handoffId" : handoff.id, "handoffUrl" : opened
        .get("handoffUrl"), "externalUrl" : opened.get("externalUrl"),
        "providerExternalUrl" : opened.get("providerExternalUrl"), "browserId" :
        opened.get("browserId"), "sessionName" : opened.get("sessionName"), "tabId":
        resolved_tab_id, "targetId": resolved_target_id, "tab" : opened.get("tab"),
        "viewStreamProvider" : handoff.view_stream_provider,
        "requiredViewStreamProvider" : handoff.view_stream_provider,
        "controlInput" : handoff.control_input, "presentationGeneration":
        presentation_generation, "presentationReceipt": presentation,
        "operatorVisible": opened.get("operatorVisible"), "open" : opened, }
    ))?;
    if allow_reopen_closed {
        Ok(RouteBoundOpenOutcome::Reopened { opened })
    } else {
        Ok(RouteBoundOpenOutcome::Opened { opened })
    }
}

fn durable_resolution_not_found(handoff_id: &str) -> Result<RouteBoundOpenOutcome, String> {
    Ok(RouteBoundOpenOutcome::NotFound {
        result: RouteBoundOpenDocument::from_compatibility(json!({
            "status": "not_found", "resolved": false, "handoffId": handoff_id,
            "message": "Remote-view handoff was not found",
        }))?,
    })
}

fn durable_resolution_converging(
    handoff: &RemoteViewHandoff,
    reason: &str,
    message: &str,
) -> Result<RouteBoundOpenOutcome, String> {
    Ok(RouteBoundOpenOutcome::Converging {
        result: RouteBoundOpenDocument::from_compatibility(json!({
            "status": "converging",
            "resolved": false,
            "handoffId": handoff.id,
            "handoffUrl": handoff.handoff_url,
            "browserId": handoff.browser_id,
            "sessionName": handoff.session_name,
            "message": message,
            "retryable": true,
            "requiredViewStreamProvider": handoff.view_stream_provider,
            "presentationReceipt": handoff.presentation_receipt,
            "operatorVisible": {"state": "not_ready", "reason": reason},
        }))?,
    })
}

pub(crate) fn durable_resolution_response_identity(
    opened: &Value,
    resolved_handoff: Option<&RemoteViewHandoff>,
    presentation_target_id: Option<&str>,
) -> (Option<String>, Option<String>) {
    let opened_tab = opened.get("tab");
    let target_id = opened_tab
        .and_then(|tab| tab.get("targetId"))
        .and_then(Value::as_str)
        .or(presentation_target_id)
        .or_else(|| resolved_handoff.and_then(|handoff| handoff.target_id.as_deref()))
        .map(str::to_string);
    let tab_id = opened_tab
        .and_then(|tab| tab.get("tabId"))
        .or_else(|| opened_tab.and_then(|tab| tab.get("id")))
        .or_else(|| opened_tab.and_then(|tab| tab.pointer("/serviceTabHandle/tabId")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| resolved_handoff.and_then(|handoff| handoff.tab_id.clone()))
        .filter(|tab_id| {
            target_id.as_deref().is_none_or(|target_id| {
                tab_id.strip_prefix("target:").unwrap_or(tab_id) == target_id
            })
        })
        .or_else(|| {
            target_id
                .as_ref()
                .map(|target_id| format!("target:{target_id}"))
        });
    (tab_id, target_id)
}

pub(crate) fn durable_handoff_observation_matches(
    observation: &RouteBoundBrowserObservation,
    handoff: &RemoteViewHandoff,
) -> bool {
    let retained_target_matches = handoff.target_id.as_deref().is_some_and(|target_id| {
        observation.active_target_id.as_deref() == Some(target_id)
            || observation
                .pages
                .iter()
                .any(|page| page.target_id == target_id)
    });
    observation.browser_present
        && handoff.browser_id.as_deref() == Some(observation.browser_id.as_str())
        && handoff.session_name.as_deref() == Some(observation.session_id.as_str())
        && handoff
            .profile_id
            .as_deref()
            .is_none_or(|profile_id| observation.runtime_profile.as_deref() == Some(profile_id))
        && retained_target_matches
}
