//! Health and target probes for persisted service-mode browser records.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use super::browser::BrowserShutdownOutcome;
use super::desktop_control_coordinator::begin_service_controller_mutation;
use super::remote_view::{route_display_socket_available, route_pool_target_string};
use super::remote_view_attachability::refresh_remote_view_attachability;
use super::service_jobs::reconcile_stale_running_service_jobs;
use super::service_lifecycle::{upsert_service_profile_and_session, ServiceLaunchMetadata};
use super::service_model::{
    advance_route_controller_authority, BrowserHealth, BrowserHealthObservation, BrowserHost,
    BrowserProcess, BrowserSession, BrowserTab, DisplayAllocation, LeaseState,
    ServiceBrowserProcessIdentity, ServiceEvent, ServiceEventKind, ServiceIncident,
    ServiceReconciliationSnapshot, ServiceState, TabLifecycle, ViewStreamProvider,
};
use super::service_retained_state::reconcile_inactive_terminal_route_quarantines;
use super::service_store::{LockedServiceStateRepository, ServiceStateRepository};

pub(super) mod boot_reconciliation;
use boot_reconciliation::{is_retired_browser, BootScope};

const CDP_PROBE_TIMEOUT: Duration = Duration::from_millis(750);
const MAX_SERVICE_EVENTS: usize = 100;

fn mark_cdp_screencast_streams_unavailable(
    browser: &mut BrowserProcess,
    reason: &str,
    health: BrowserHealth,
) {
    for stream in &mut browser.view_streams {
        if stream.provider != ViewStreamProvider::CdpScreencast {
            continue;
        }
        stream.control_input = None;
        stream.url = None;
        stream.frame_url = None;
        stream.external_url = None;
        stream.read_only = true;
        stream.readiness = Some(json!({
            "state": "unavailable",
            "reason": reason,
            "browserId": browser.id,
            "health": health,
        }));
        stream.remote_readiness = None;
    }
}

/// Structured reason for browser recovery, preserved in event details for clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRecoveryReasonKind {
    ProcessExited,
    CdpDisconnected,
    UnreachableEndpoint,
    DegradedTargets,
    OperatorRequestedClose,
    PersistedUnhealthyState,
    Unknown,
}

impl BrowserRecoveryReasonKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProcessExited => "process_exited",
            Self::CdpDisconnected => "cdp_disconnected",
            Self::UnreachableEndpoint => "unreachable_endpoint",
            Self::DegradedTargets => "degraded_targets",
            Self::OperatorRequestedClose => "operator_requested_close",
            Self::PersistedUnhealthyState => "persisted_unhealthy_state",
            Self::Unknown => "unknown",
        }
    }
}

/// Stable client-facing cause for browser process exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserProcessExitCause {
    UnexpectedProcessExit,
    OperatorRequestedClose,
}

impl BrowserProcessExitCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnexpectedProcessExit => "unexpected_process_exit",
            Self::OperatorRequestedClose => "operator_requested_close",
        }
    }
}

pub fn recovery_reason_kind_for_health(health: BrowserHealth) -> BrowserRecoveryReasonKind {
    match health {
        BrowserHealth::ProcessExited => BrowserRecoveryReasonKind::ProcessExited,
        BrowserHealth::CdpDisconnected => BrowserRecoveryReasonKind::CdpDisconnected,
        BrowserHealth::Unreachable => BrowserRecoveryReasonKind::UnreachableEndpoint,
        BrowserHealth::Degraded => BrowserRecoveryReasonKind::DegradedTargets,
        BrowserHealth::Closing => BrowserRecoveryReasonKind::OperatorRequestedClose,
        BrowserHealth::Faulted => BrowserRecoveryReasonKind::Unknown,
        BrowserHealth::NotStarted
        | BrowserHealth::Launching
        | BrowserHealth::Ready
        | BrowserHealth::Reconnecting => BrowserRecoveryReasonKind::PersistedUnhealthyState,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserRecoveryPolicy {
    pub attempt: u64,
    pub retry_budget: u64,
    pub retry_budget_exceeded: bool,
    pub next_retry_delay_ms: u64,
    pub source: BrowserRecoveryPolicySource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRecoveryPolicyValueSource {
    Default,
    Config,
    Env,
    Cli,
}

impl BrowserRecoveryPolicyValueSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Config => "config",
            Self::Env => "env",
            Self::Cli => "cli",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "config" => Self::Config,
            "env" => Self::Env,
            "cli" => Self::Cli,
            _ => Self::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserRecoveryPolicySource {
    pub retry_budget: BrowserRecoveryPolicyValueSource,
    pub base_backoff_ms: BrowserRecoveryPolicyValueSource,
    pub max_backoff_ms: BrowserRecoveryPolicyValueSource,
}

impl Default for BrowserRecoveryPolicySource {
    fn default() -> Self {
        Self {
            retry_budget: BrowserRecoveryPolicyValueSource::Default,
            base_backoff_ms: BrowserRecoveryPolicyValueSource::Default,
            max_backoff_ms: BrowserRecoveryPolicyValueSource::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserRecoveryPolicyConfig {
    pub retry_budget: u64,
    pub base_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub source: BrowserRecoveryPolicySource,
}

impl Default for BrowserRecoveryPolicyConfig {
    fn default() -> Self {
        Self {
            retry_budget: 3,
            base_backoff_ms: 1_000,
            max_backoff_ms: 30_000,
            source: BrowserRecoveryPolicySource::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BrowserRecoveryPersistence {
    NotRecorded,
    Recorded,
    Blocked(String),
}

impl BrowserRecoveryPersistence {
    pub(crate) fn recorded(&self) -> bool {
        matches!(self, Self::Recorded | Self::Blocked(_))
    }
}

pub(crate) fn recovery_policy_for_next_attempt(
    service_state: &ServiceState,
    browser_id: &str,
    policy_config: BrowserRecoveryPolicyConfig,
) -> BrowserRecoveryPolicy {
    let prior_attempts = service_state
        .events
        .iter()
        .rev()
        .take_while(|event| {
            let is_ready_boundary = event.kind == ServiceEventKind::BrowserHealthChanged
                && event.browser_id.as_deref() == Some(browser_id)
                && event.current_health == Some(BrowserHealth::Ready);
            let is_override_boundary = event.kind == ServiceEventKind::BrowserRecoveryOverride
                && event.browser_id.as_deref() == Some(browser_id);
            !(is_ready_boundary || is_override_boundary)
        })
        .filter(|event| {
            event.kind == ServiceEventKind::BrowserRecoveryStarted
                && event.browser_id.as_deref() == Some(browser_id)
        })
        .count() as u64;
    let attempt = prior_attempts + 1;
    BrowserRecoveryPolicy {
        attempt,
        retry_budget: policy_config.retry_budget,
        retry_budget_exceeded: attempt > policy_config.retry_budget,
        next_retry_delay_ms: recovery_backoff_delay_ms(attempt, policy_config),
        source: policy_config.source,
    }
}

fn recovery_backoff_delay_ms(attempt: u64, policy_config: BrowserRecoveryPolicyConfig) -> u64 {
    let multiplier = 1_u64
        .checked_shl(attempt.saturating_sub(1) as u32)
        .unwrap_or(u64::MAX);
    policy_config
        .base_backoff_ms
        .saturating_mul(multiplier)
        .min(policy_config.max_backoff_ms)
}

fn recovery_reason_kind_value_for_health(health: BrowserHealth) -> Option<serde_json::Value> {
    matches!(
        health,
        BrowserHealth::Degraded
            | BrowserHealth::Unreachable
            | BrowserHealth::ProcessExited
            | BrowserHealth::CdpDisconnected
            | BrowserHealth::Closing
            | BrowserHealth::Faulted
    )
    .then(|| serde_json::json!(recovery_reason_kind_for_health(health).as_str()))
}

fn process_exit_cause_for_health(health: BrowserHealth) -> Option<BrowserProcessExitCause> {
    match health {
        BrowserHealth::ProcessExited => Some(BrowserProcessExitCause::UnexpectedProcessExit),
        BrowserHealth::Closing => Some(BrowserProcessExitCause::OperatorRequestedClose),
        _ => None,
    }
}

fn process_exit_cause_for_recovery_reason(
    reason_kind: BrowserRecoveryReasonKind,
) -> Option<BrowserProcessExitCause> {
    match reason_kind {
        BrowserRecoveryReasonKind::ProcessExited => {
            Some(BrowserProcessExitCause::UnexpectedProcessExit)
        }
        BrowserRecoveryReasonKind::OperatorRequestedClose => {
            Some(BrowserProcessExitCause::OperatorRequestedClose)
        }
        _ => None,
    }
}

fn failure_class_for_health(health: BrowserHealth) -> Option<&'static str> {
    match health {
        BrowserHealth::ProcessExited => Some("browser_process_exited"),
        BrowserHealth::CdpDisconnected => Some("cdp_unresponsive"),
        BrowserHealth::Unreachable => Some("cdp_endpoint_unreachable"),
        BrowserHealth::Degraded => Some("target_discovery_failed"),
        BrowserHealth::Faulted => Some("browser_recovery_faulted"),
        _ => None,
    }
}

fn failure_class_for_recovery_reason(
    reason_kind: BrowserRecoveryReasonKind,
) -> Option<&'static str> {
    match reason_kind {
        BrowserRecoveryReasonKind::ProcessExited => Some("browser_process_exited"),
        BrowserRecoveryReasonKind::CdpDisconnected => Some("cdp_unresponsive"),
        BrowserRecoveryReasonKind::UnreachableEndpoint => Some("cdp_endpoint_unreachable"),
        BrowserRecoveryReasonKind::DegradedTargets => Some("target_discovery_failed"),
        BrowserRecoveryReasonKind::Unknown => Some("browser_recovery_faulted"),
        _ => None,
    }
}

fn browser_health_observation(
    current: &BrowserProcess,
    details: Option<&serde_json::Value>,
) -> BrowserHealthObservation {
    BrowserHealthObservation {
        observed_at: current_timestamp(),
        health: current.health,
        reason_kind: details
            .and_then(|value| value.get("currentReasonKind"))
            .and_then(|value| value.as_str())
            .map(str::to_string),
        failure_class: details
            .and_then(|value| value.get("failureClass"))
            .and_then(|value| value.as_str())
            .map(str::to_string),
        process_exit_cause: details
            .and_then(|value| value.get("processExitCause"))
            .and_then(|value| value.as_str())
            .map(str::to_string),
        message: current.last_error.clone(),
        details: details.cloned(),
    }
}

pub fn browser_health_observation_details(
    current: &BrowserProcess,
    extra_details: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut details = serde_json::json!({
        "currentError": current.last_error,
    });
    if let Some(reason_kind) = recovery_reason_kind_value_for_health(current.health) {
        details["currentReasonKind"] = reason_kind;
    }
    if let Some(failure_class) = failure_class_for_health(current.health) {
        details["failureClass"] = serde_json::json!(failure_class);
    }
    if let Some(cause) = process_exit_cause_for_health(current.health) {
        details["processExitCause"] = serde_json::json!(cause.as_str());
    }
    if let Some(serde_json::Value::Object(extra)) = extra_details {
        if let Some(details) = details.as_object_mut() {
            for (key, value) in extra {
                details.insert(key, value);
            }
        }
    }
    details
}

pub fn apply_browser_health_observation(
    browser: &mut BrowserProcess,
    details: Option<&serde_json::Value>,
) {
    if matches!(
        browser.health,
        BrowserHealth::Ready | BrowserHealth::NotStarted
    ) {
        browser.last_health_observation = None;
    } else {
        browser.last_health_observation = Some(browser_health_observation(browser, details));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceReconcileSummary {
    pub browser_count: usize,
    pub changed_browsers: usize,
    pub expired_session_leases: Vec<String>,
    pub remote_view_repair: RemoteViewReconcileRepair,
}

pub async fn reconcile_service_state(state: &mut ServiceState) -> ServiceReconcileSummary {
    reconcile_service_state_with_controller_fence(state, false)
        .await
        .0
}

async fn reconcile_service_state_with_controller_fence(
    state: &mut ServiceState,
    controller_fence_held: bool,
) -> (ServiceReconcileSummary, bool) {
    let before = state.clone();
    let reconciled_at = current_timestamp();
    let boot_scope = BootScope::observe(state);
    let boot_recovery = boot_scope.reconcile(state, &reconciled_at);
    let boot_records_changed = boot_recovery.changed();
    let closed_seeding_handoffs =
        super::service_config::refresh_profile_seeding_handoff_lifecycles(state);
    let reconciled_stale_running_jobs =
        reconcile_stale_running_service_jobs(state, reconciled_at.as_str());
    let reconciled_stale_running_job_count = reconciled_stale_running_jobs.len();
    refresh_persisted_browser_health(state).await;
    let merged_duplicate_browsers = merge_duplicate_live_browser_records(state);
    reconcile_live_browser_targets(state, &boot_scope).await;
    let mut remote_view_repair = reconcile_remote_view_state(state, controller_fence_held);
    remote_view_repair.completed_acquisition_rollbacks =
        reconcile_inactive_terminal_route_quarantines(state, &before, reconciled_at.as_str());
    let mut expired_session_leases = boot_recovery.expired_sessions;
    expired_session_leases.extend(state.expire_stale_session_leases_with_orphan_filter(
        &reconciled_at,
        boot_scope.current(),
        |session| !boot_scope.requires_boot_verification(session.boot_epoch.as_deref()),
    ));
    expired_session_leases.sort();
    remote_view_repair.expired_viewer_leases += boot_recovery.expired_viewers;
    let completed_runtime_lifecycles =
        boot_recovery.completed_lifecycles + reconcile_absent_runtime_lifecycles(state);
    normalize_ready_browsers_without_runtime_evidence(state, &boot_scope);
    state.refresh_service_tab_handles();
    record_health_transition_events(state, &before);
    record_tab_lifecycle_events(state, &before);
    let removed_terminated_browsers = remove_post_termination_browser_history(state, &boot_scope);
    state.refresh_service_tab_handles();
    let changed_browsers = changed_browser_count(state, &before);

    let summary = ServiceReconcileSummary {
        browser_count: state.browsers.len(),
        changed_browsers,
        expired_session_leases,
        remote_view_repair,
    };
    state.reconciliation = Some(ServiceReconciliationSnapshot {
        last_reconciled_at: Some(reconciled_at),
        last_error: None,
        browser_count: summary.browser_count,
        changed_browsers: summary.changed_browsers,
    });
    push_service_event(
        state,
        ServiceEvent {
            kind: ServiceEventKind::Reconciliation,
            message: format!(
                "Reconciled {} browser records, {} changed",
                summary.browser_count, summary.changed_browsers
            ),
            details: Some(serde_json::json!({
                "browserCount": summary.browser_count,
                "changedBrowsers": summary.changed_browsers,
                "removedTerminatedBrowsers": removed_terminated_browsers,
                "mergedDuplicateBrowsers": merged_duplicate_browsers,
                "expiredSessionLeases": summary.expired_session_leases.clone(),
                "expiredSessionLeaseCount": summary.expired_session_leases.len(),
                "completedRuntimeLifecycles": completed_runtime_lifecycles,
                "closedSeedingHandoffCount": closed_seeding_handoffs,
                "reconciledStaleRunningJobs": reconciled_stale_running_jobs,
                "reconciledStaleRunningJobCount": reconciled_stale_running_job_count,
                "tabCount": state.tabs.len(),
                "changedTabs": changed_tab_count(state, &before),
                "remoteView": summary.remote_view_repair.to_json(),
            })),
            ..new_service_event()
        },
    );
    (summary, boot_records_changed)
}

pub(crate) fn reconcile_absent_runtime_lifecycles(state: &mut ServiceState) -> usize {
    use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

    let boot_scope = BootScope::observe(state);
    let profile_roots = state
        .profiles
        .values()
        .flat_map(|profile| {
            let Some(user_data_dir) = profile.user_data_dir.as_deref() else {
                return Vec::new();
            };
            let mut candidates = vec![PathBuf::from(user_data_dir)];
            if user_data_dir == profile.id {
                if let Ok(managed_root) =
                    crate::runtime_profile::runtime_profile_user_data_dir(&profile.id)
                {
                    candidates.push(managed_root);
                }
            }
            candidates
        })
        .filter_map(|profile_root| {
            let digest =
                agent_browser_lease_authority::canonical_profile_identity_digest(&profile_root)
                    .ok()?;
            Some((digest, profile_root))
        })
        .collect::<BTreeMap<_, _>>();
    let candidates = state
        .runtime_owner_registry
        .lifecycle_records()
        .values()
        .filter(|lifecycle| {
            !boot_scope.requires_boot_verification(lifecycle.boot_epoch.as_deref())
                && matches!(
                    (
                        lifecycle.lifecycle_state,
                        lifecycle.cleanup_obligation_state
                    ),
                    (
                        RuntimeLaneLifecycleState::Closing | RuntimeLaneLifecycleState::Ready,
                        CleanupObligationState::Owned
                    ) | (
                        RuntimeLaneLifecycleState::Transferring,
                        CleanupObligationState::Transferring
                    )
                )
        })
        .filter_map(|lifecycle| {
            let owner = state
                .runtime_owner_registry
                .owner(&lifecycle.profile_identity_digest)?;
            let process_group_id = lifecycle.process_group_id?;
            let profile_root = profile_roots.get(&lifecycle.profile_identity_digest)?;
            if owner.browser_id != lifecycle.logical_browser_id
                || owner.owner_generation != lifecycle.owner_generation
                || process_group_is_running(process_group_id)
            {
                return None;
            }
            let abandoned_ready = lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Ready;
            let abandoned_transfer =
                lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Transferring;
            if (abandoned_ready || abandoned_transfer)
                && (state.browsers.contains_key(&lifecycle.logical_browser_id)
                    || state.sessions.values().any(|session| {
                        session
                            .browser_ids
                            .iter()
                            .any(|browser_id| browser_id == &lifecycle.logical_browser_id)
                    })
                    || state
                        .tabs
                        .values()
                        .any(|tab| tab.browser_id == lifecycle.logical_browser_id))
            {
                return None;
            }
            let profile_lock_evidence =
                reconciled_profile_lock_evidence(profile_root, process_group_id)?;
            Some((
                lifecycle.logical_browser_id.clone(),
                lifecycle.profile_identity_digest.clone(),
                lifecycle.owner_generation,
                process_group_id,
                profile_lock_evidence,
                abandoned_ready,
                abandoned_transfer,
            ))
        })
        .collect::<Vec<_>>();

    candidates
        .into_iter()
        .filter(
            |(
                logical_browser_id,
                profile_identity_digest,
                owner_generation,
                process_group_id,
                profile_lock_evidence,
                abandoned_ready,
                abandoned_transfer,
            )| {
                let mut evidence = vec![
                    format!("service_reconcile_process_group_absent:{process_group_id}"),
                    profile_lock_evidence.clone(),
                ];
                if *abandoned_ready || *abandoned_transfer {
                    evidence.push("service_reconcile_browser_projection_absent".to_string());
                }
                if *abandoned_transfer {
                    evidence.push("service_reconcile_transfer_authority_absent".to_string());
                    crate::native::runtime_lifecycle::complete_reconciled_abandoned_transfer_lane(
                        &mut state.runtime_owner_registry,
                        logical_browser_id.clone(),
                        profile_identity_digest.clone(),
                        *owner_generation,
                        evidence,
                    )
                    .is_ok()
                } else if *abandoned_ready {
                    crate::native::runtime_lifecycle::complete_reconciled_abandoned_ready_lane(
                        &mut state.runtime_owner_registry,
                        logical_browser_id.clone(),
                        profile_identity_digest.clone(),
                        *owner_generation,
                        evidence,
                    )
                    .is_ok()
                } else {
                    crate::native::runtime_lifecycle::complete_reconciled_close(
                        &mut state.runtime_owner_registry,
                        logical_browser_id.clone(),
                        profile_identity_digest.clone(),
                        *owner_generation,
                        evidence,
                    )
                    .is_ok()
                }
            },
        )
        .count()
}

fn reconciled_profile_lock_evidence(profile_root: &Path, process_group_id: u32) -> Option<String> {
    let lock_path = profile_root.join("SingletonLock");
    match fs::symlink_metadata(&lock_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some("service_reconcile_profile_lock_absent".to_string())
        }
        #[cfg(unix)]
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = fs::read_link(lock_path).ok()?;
            let target = target.file_name()?.to_str()?;
            let lock_pid = target.rsplit_once('-')?.1.parse::<u32>().ok()?;
            (lock_pid == process_group_id && !process_is_running(lock_pid))
                .then(|| format!("service_reconcile_profile_lock_stale_pid_absent:{lock_pid}"))
        }
        _ => None,
    }
}

#[cfg(unix)]
fn process_group_is_running(process_group_id: u32) -> bool {
    let result = unsafe { libc::kill(-(process_group_id as i32), 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(unix)]
fn process_is_running(pid: u32) -> bool {
    let result = unsafe { libc::kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn process_group_is_running(_process_group_id: u32) -> bool {
    true
}

fn merge_duplicate_live_browser_records(state: &mut ServiceState) -> usize {
    let mut endpoint_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let boot_scope = BootScope::observe(state);
    for (browser_id, browser) in &state.browsers {
        if browser.health != BrowserHealth::Ready
            || boot_scope.requires_boot_verification(browser.boot_epoch.as_deref())
        {
            continue;
        }
        let Some(endpoint) = browser.cdp_endpoint.as_deref().map(str::trim) else {
            continue;
        };
        if endpoint.is_empty() {
            continue;
        }
        endpoint_groups
            .entry(endpoint.to_string())
            .or_default()
            .push(browser_id.clone());
    }

    let mut merged = 0;
    for mut browser_ids in endpoint_groups.into_values() {
        browser_ids.sort_by(|left, right| {
            let left_browser = state.browsers.get(left);
            let right_browser = state.browsers.get(right);
            duplicate_browser_canonical_score(right_browser)
                .cmp(&duplicate_browser_canonical_score(left_browser))
                .then_with(|| left.cmp(right))
        });
        let Some(canonical_browser_id) = browser_ids.first().cloned() else {
            continue;
        };
        for duplicate_browser_id in browser_ids.into_iter().skip(1) {
            if duplicate_browser_id == canonical_browser_id {
                continue;
            }
            if merge_duplicate_browser_record(state, &canonical_browser_id, &duplicate_browser_id) {
                merged += 1;
            }
        }
    }
    merged
}

fn duplicate_browser_canonical_score(browser: Option<&BrowserProcess>) -> (u8, u8, usize, usize) {
    let Some(browser) = browser else {
        return (0, 0, 0, 0);
    };
    (
        u8::from(browser.pid.is_some()),
        u8::from(browser.display_name.is_some()),
        browser.active_session_ids.len(),
        browser.view_streams.len(),
    )
}

fn merge_duplicate_browser_record(
    state: &mut ServiceState,
    canonical_browser_id: &str,
    duplicate_browser_id: &str,
) -> bool {
    let Some(duplicate_browser) = state.browsers.remove(duplicate_browser_id) else {
        return false;
    };
    let Some(canonical_browser) = state.browsers.get_mut(canonical_browser_id) else {
        state
            .browsers
            .insert(duplicate_browser_id.to_string(), duplicate_browser);
        return false;
    };

    for session_id in &duplicate_browser.active_session_ids {
        merge_unique(
            &mut canonical_browser.active_session_ids,
            session_id.clone(),
        );
    }
    for stream in duplicate_browser.view_streams {
        if !canonical_browser
            .view_streams
            .iter()
            .any(|candidate| candidate.id == stream.id)
        {
            canonical_browser.view_streams.push(stream);
        }
    }
    if canonical_browser.display_allocation_id.is_none() {
        canonical_browser.display_allocation_id = duplicate_browser.display_allocation_id.clone();
    }

    for session in state.sessions.values_mut() {
        let referenced_duplicate = session
            .browser_ids
            .iter()
            .any(|browser_id| browser_id == duplicate_browser_id);
        if referenced_duplicate {
            session
                .browser_ids
                .retain(|browser_id| browser_id != duplicate_browser_id);
            merge_unique(&mut session.browser_ids, canonical_browser_id.to_string());
        }
    }
    clear_same_browser_profile_lease_conflicts(state, canonical_browser_id);

    for tab in state.tabs.values_mut() {
        if tab.browser_id == duplicate_browser_id {
            tab.browser_id = canonical_browser_id.to_string();
        }
    }
    for allocation in state.display_allocations.values_mut() {
        if allocation.owner_browser_id.as_deref() == Some(duplicate_browser_id) {
            allocation.owner_browser_id = Some(canonical_browser_id.to_string());
            if duplicate_browser.display_allocation_id.as_deref() == Some(allocation.id.as_str())
                && state
                    .browsers
                    .get(canonical_browser_id)
                    .and_then(|browser| browser.display_allocation_id.as_deref())
                    != Some(allocation.id.as_str())
            {
                allocation.state = "released".to_string();
                allocation.updated_at = Some(current_timestamp());
                allocation.readiness = Some(json!({
                    "state": "released",
                    "reason": "duplicate_browser_record_merged",
                    "canonicalBrowserId": canonical_browser_id,
                    "duplicateBrowserId": duplicate_browser_id,
                    "updatedAt": allocation.updated_at,
                }));
            }
        }
    }
    for route in state.remote_view_routes.values_mut() {
        if route.browser_id.as_deref() == Some(duplicate_browser_id) {
            route.browser_id = Some(canonical_browser_id.to_string());
        }
    }
    for lease in state.viewer_leases.values_mut() {
        if lease.browser_id.as_deref() == Some(duplicate_browser_id) {
            lease.browser_id = Some(canonical_browser_id.to_string());
        }
    }

    push_service_event(
        state,
        ServiceEvent {
            kind: ServiceEventKind::Reconciliation,
            message: format!(
                "Merged duplicate browser record {} into {}",
                duplicate_browser_id, canonical_browser_id
            ),
            browser_id: Some(canonical_browser_id.to_string()),
            details: Some(json!({
                "action": "duplicate_browser_record_merged",
                "canonicalBrowserId": canonical_browser_id,
                "duplicateBrowserId": duplicate_browser_id,
                "cdpEndpoint": duplicate_browser.cdp_endpoint,
                "activeSessionIds": duplicate_browser.active_session_ids,
            })),
            ..new_service_event()
        },
    );
    true
}

fn clear_same_browser_profile_lease_conflicts(state: &mut ServiceState, browser_id: &str) {
    let session_ids = state
        .sessions
        .iter()
        .filter_map(|(session_id, session)| {
            session
                .browser_ids
                .iter()
                .any(|candidate| candidate == browser_id)
                .then_some(session_id.clone())
        })
        .collect::<BTreeSet<_>>();
    if session_ids.len() <= 1 {
        return;
    }
    for session_id in &session_ids {
        if let Some(session) = state.sessions.get_mut(session_id) {
            session
                .profile_lease_conflict_session_ids
                .retain(|conflict_id| !session_ids.contains(conflict_id));
        }
    }
}

/// Record the local boot or recover its previous attachments before the daemon
/// admits work. A same-boot start avoids unrelated browser and viewer probes.
pub(crate) async fn reconcile_service_boot_at_startup() -> Result<(), String> {
    let repository = LockedServiceStateRepository::default_json()?;
    let before = repository.load_snapshot()?;
    let boot_scope = BootScope::observe(&before);
    if boot_scope.has_previous_local_boot() {
        let mut candidate = before.clone();
        if boot_scope
            .reconcile(&mut candidate, &current_timestamp())
            .changed()
        {
            reconcile_service_state_in_repository(&repository).await?;
            return Ok(());
        }
    }
    let mut recorded = before.boot_hosts.clone();
    boot_scope.record_current_boot(&mut recorded);
    if recorded != before.boot_hosts {
        repository.mutate(|state| {
            if state.boot_hosts == before.boot_hosts {
                state.boot_hosts = recorded.clone();
            }
            Ok(())
        })?;
    }
    Ok(())
}

pub async fn reconcile_persisted_service_state() -> Result<ServiceReconcileSummary, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    reconcile_service_state_in_repository(&repository).await
}

pub async fn reconcile_service_state_in_repository(
    repository: &impl ServiceStateRepository,
) -> Result<ServiceReconcileSummary, String> {
    let before = repository.load_snapshot()?;
    let mut reconciled_state = before.clone();
    let (summary, boot_records_changed) =
        reconcile_service_state_with_controller_fence(&mut reconciled_state, true).await;
    let controller_routes_to_change =
        reconciled_controller_authority_changes(&before, &reconciled_state);
    let _controller_mutations = controller_routes_to_change
        .iter()
        .map(|route_id| begin_service_controller_mutation(&before, route_id))
        .collect::<Result<Vec<_>, _>>()?;
    if boot_records_changed {
        // Browser, attachment, route and owner transitions form one recovery.
        // A new occupant or renewed attachment invalidates the entire census.
        repository.mutate(|state| {
            if !state.payload_eq_ignoring_revision(&before) {
                return Err("service_boot_reconciliation_snapshot_changed".into());
            }
            let revision = state.state_revision();
            *state = reconciled_state.clone();
            state.state_revision = revision;
            Ok(())
        })?;
    } else {
        persist_reconciled_service_state_in_repository(repository, &before, &reconciled_state)?;
    }
    Ok(summary)
}

/// Return only routes whose persisted primary-controller authority would change.
/// Health and readiness refreshes must not cancel an active desktop interaction.
fn reconciled_controller_authority_changes(
    before: &ServiceState,
    reconciled: &ServiceState,
) -> Vec<String> {
    before
        .remote_view_routes
        .iter()
        .filter(|(route_id, route)| {
            reconciled
                .remote_view_routes
                .get(*route_id)
                .is_some_and(|candidate| {
                    candidate.controller_lease_id != route.controller_lease_id
                        || candidate.controller_epoch != route.controller_epoch
                })
        })
        .map(|(route_id, _route)| route_id.clone())
        .collect()
}

pub fn persist_reconciled_service_state_in_repository(
    repository: &impl ServiceStateRepository,
    before: &ServiceState,
    reconciled: &ServiceState,
) -> Result<(), String> {
    let before = before.clone();
    let reconciled = reconciled.clone();
    repository.mutate(|state| {
        merge_reconciled_service_state(state, &before, &reconciled);
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
pub fn persist_service_browser_record_in_repository(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    host: BrowserHost,
    health: BrowserHealth,
    pid: Option<u32>,
    cdp_endpoint: Option<String>,
    last_error: Option<String>,
    metadata: Option<ServiceLaunchMetadata>,
    process_identity: Option<ServiceBrowserProcessIdentity>,
) -> Result<(), String> {
    let boot_epoch = crate::process_identity::current_boot_epoch();
    repository.mutate(|service_state| {
        let id = service_browser_id_for_session(session_id);
        let previous = service_state.browsers.get(&id).cloned();
        // Connecting to the same retained process observes its health; it does
        // not launch a new browser. Keep its launch posture and display binding
        // instead of replacing them with the CDP connection's empty metadata.
        let retained_attachment = host == BrowserHost::AttachedExisting
            && previous.as_ref().is_some_and(|browser| {
                browser.boot_epoch.is_some()
                    && browser.boot_epoch == boot_epoch
                    && browser.pid == pid
                    && browser.cdp_endpoint.is_some()
                    && browser.cdp_endpoint == cdp_endpoint
                    && metadata.as_ref().is_none_or(|metadata| {
                        metadata.profile_id.is_none() || metadata.profile_id == browser.profile_id
                    })
            })
            && process_identity.as_ref().is_some_and(|observed| {
                !observed.process_identity.start_token.is_empty()
                    && observed.process_identity.executable_path.is_some()
                    && Some(observed.process_identity.pid) == pid
                    && service_state
                        .browser_process_identities
                        .get(&id)
                        .is_some_and(|retained| {
                            retained.process_identity == observed.process_identity
                        })
            });
        if retained_attachment {
            let mut browser = previous.clone().expect("retained attachment has a browser");
            browser.health = health;
            browser.last_error = last_error.clone();
            let details = browser_health_observation_details(&browser, None);
            apply_browser_health_observation(&mut browser, Some(&details));
            record_browser_health_changed_event(service_state, &id, previous.as_ref(), &browser);
            service_state.browsers.insert(id, browser);
            refresh_remote_view_attachability(service_state);
            return Ok(());
        }
        let profile_id = metadata
            .as_ref()
            .and_then(|metadata| metadata.profile_id.clone())
            .or_else(|| {
                previous
                    .as_ref()
                    .and_then(|browser| browser.profile_id.clone())
            });
        let (view_streams, display_isolation, display_name) = match metadata.as_ref() {
            Some(metadata) => (
                metadata.view_streams.clone(),
                metadata.display_isolation.clone(),
                metadata.display_name.clone(),
            ),
            None => (
                previous
                    .as_ref()
                    .map(|browser| browser.view_streams.clone())
                    .unwrap_or_default(),
                previous
                    .as_ref()
                    .and_then(|browser| browser.display_isolation.clone()),
                previous
                    .as_ref()
                    .and_then(|browser| browser.display_name.clone()),
            ),
        };
        let mut browser = BrowserProcess {
            id: id.clone(),
            boot_epoch: boot_epoch.clone(),
            profile_id: profile_id.clone(),
            host,
            health,
            display_isolation,
            display_name,
            display_allocation_id: previous
                .as_ref()
                .and_then(|browser| browser.display_allocation_id.clone()),
            pid,
            cdp_endpoint: cdp_endpoint.clone(),
            view_streams,
            active_session_ids: vec![session_id.to_string()],
            tab_handles: previous
                .as_ref()
                .map(|browser| browser.tab_handles.clone())
                .unwrap_or_default(),
            last_error: last_error.clone(),
            last_health_observation: None,
            attachability: None,
            record_provenance: previous
                .as_ref()
                .and_then(|browser| browser.record_provenance.clone()),
        };
        if pid.is_none() {
            service_state
                .protected_browser_owner_observations
                .remove(&id);
        } else if let Some(metadata) = metadata.as_ref() {
            match metadata.protected_browser_owner_observation.as_ref() {
                Some(observation) => {
                    validate_protected_browser_owner_observation(
                        observation,
                        &id,
                        session_id,
                        pid,
                    )?;
                    service_state
                        .protected_browser_owner_observations
                        .insert(id.clone(), observation.clone());
                }
                None => {
                    service_state
                        .protected_browser_owner_observations
                        .remove(&id);
                }
            }
        }
        upsert_browser_display_allocation(
            service_state,
            session_id,
            &mut browser,
            metadata.as_ref(),
        );
        let observation_details = browser_health_observation_details(&browser, None);
        apply_browser_health_observation(&mut browser, Some(&observation_details));
        let metadata_changed = if let Some(metadata) = metadata.as_ref() {
            let previous_profile = profile_id
                .as_ref()
                .and_then(|profile_id| service_state.profiles.get(profile_id).cloned());
            let previous_session = service_state.sessions.get(session_id).cloned();
            upsert_service_profile_and_session(
                service_state,
                session_id,
                profile_id.clone(),
                metadata,
            );
            let current_profile = profile_id
                .as_ref()
                .and_then(|profile_id| service_state.profiles.get(profile_id).cloned());
            let current_session = service_state.sessions.get(session_id).cloned();
            previous_profile != current_profile || previous_session != current_session
        } else {
            false
        };
        record_browser_health_changed_event(service_state, &id, previous.as_ref(), &browser);
        if let Some(process_identity) = process_identity.clone() {
            service_state
                .browser_process_identities
                .insert(id.clone(), process_identity);
        } else if pid.is_none() {
            service_state.browser_process_identities.remove(&id);
        }
        if metadata_changed {
            record_browser_launch_recorded_event(
                service_state,
                &id,
                previous.as_ref(),
                &browser,
                metadata.as_ref(),
            );
        }
        service_state.browsers.insert(id, browser);
        refresh_remote_view_attachability(service_state);
        Ok(())
    })
}

pub(crate) fn validate_protected_browser_owner_observation(
    observation: &crate::native::service_model::ProtectedBrowserOwnerObservation,
    browser_id: &str,
    session_id: &str,
    pid: Option<u32>,
) -> Result<(), String> {
    validate_protected_browser_owner_observation_record(observation, browser_id, session_id)?;
    if Some(observation.process_pid) != pid {
        return Err("protected_browser_owner_observation_invalid".to_string());
    }
    Ok(())
}

/// Validate retained receipt structure without claiming a current browser exists.
pub(crate) fn validate_protected_browser_owner_observation_record(
    observation: &crate::native::service_model::ProtectedBrowserOwnerObservation,
    browser_id: &str,
    session_id: &str,
) -> Result<(), String> {
    let observed_at = chrono::DateTime::parse_from_rfc3339(&observation.observed_at)
        .map_err(|_| "protected_browser_owner_observation_invalid".to_string())?;
    let freshness_expires_at =
        chrono::DateTime::parse_from_rfc3339(&observation.freshness_expires_at)
            .map_err(|_| "protected_browser_owner_observation_invalid".to_string())?;
    let valid_digest = |value: &str| {
        value.strip_prefix("sha256:").is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    };
    if observation.schema_version != "agent-browser.protected-browser-owner-observation.v1"
        || observation.source != "protected_lease_authority_receipt"
        || observation.operational_authority
        || observation.authority_receipt_id.trim().is_empty()
        || observation.owner_id.trim().is_empty()
        || observation.owner_generation == 0
        || observation.logical_browser_id.trim().is_empty()
        || browser_id != service_browser_id_for_session(session_id)
        || observation.daemon_session_route != session_id
        || !valid_digest(&observation.process_instance_digest)
        || observation.process_pid <= 1
        || observation.owner_revision == 0
        || freshness_expires_at <= observed_at
        || freshness_expires_at - observed_at > chrono::Duration::seconds(60)
    {
        return Err("protected_browser_owner_observation_invalid".to_string());
    }
    Ok(())
}

pub(crate) fn validate_protected_browser_owner_observation_for_inventory(
    observation: &crate::native::service_model::ProtectedBrowserOwnerObservation,
    browser: &BrowserProcess,
) -> Result<(), String> {
    // Inventory is an observational surface. A terminal browser may retain the
    // last structurally valid owner receipt after its process PID is cleared.
    // Accept that history without treating it as current process authority;
    // live and nonterminal rows still require an exact PID binding.
    validate_protected_browser_owner_observation_record(
        observation,
        &browser.id,
        &observation.daemon_session_route,
    )?;
    if browser.pid == Some(observation.process_pid)
        || (browser.pid.is_none()
            && matches!(
                browser.health,
                BrowserHealth::NotStarted
                    | BrowserHealth::ProcessExited
                    | BrowserHealth::Closing
                    | BrowserHealth::Faulted
            ))
    {
        return Ok(());
    }
    Err("protected_browser_owner_observation_invalid".to_string())
}

pub(crate) fn remove_browser_operational_record(
    service_state: &mut ServiceState,
    browser_id: &str,
    explicit_session_id: Option<&str>,
) -> usize {
    let removed_browser = service_state.browsers.remove(browser_id);
    service_state.browser_process_identities.remove(browser_id);
    service_state
        .protected_browser_owner_observations
        .remove(browser_id);
    let mut related_session_ids = BTreeSet::new();
    if let Some(session_id) = explicit_session_id {
        related_session_ids.insert(session_id.to_string());
    }
    if let Some(browser) = removed_browser.as_ref() {
        related_session_ids.extend(browser.active_session_ids.iter().cloned());
    }
    for (session_id, session) in &service_state.sessions {
        if session.browser_ids.iter().any(|id| id == browser_id) {
            related_session_ids.insert(session_id.clone());
        }
    }

    let tab_ids = service_state
        .tabs
        .iter()
        .filter(|(_, tab)| tab.browser_id == browser_id)
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    for tab_id in &tab_ids {
        service_state.tabs.remove(tab_id);
    }

    for session in service_state.sessions.values_mut() {
        session.tab_ids.retain(|tab_id| !tab_ids.contains(tab_id));
        session.browser_ids.retain(|id| id != browser_id);
    }

    let removable_session_ids = related_session_ids
        .into_iter()
        .filter(|session_id| {
            service_state
                .sessions
                .get(session_id)
                .is_some_and(|session| session.browser_ids.is_empty() && session.tab_ids.is_empty())
        })
        .collect::<Vec<_>>();
    for session_id in &removable_session_ids {
        service_state.sessions.remove(session_id);
    }
    for browser in service_state.browsers.values_mut() {
        browser
            .active_session_ids
            .retain(|session_id| !removable_session_ids.contains(session_id));
    }
    service_state.refresh_derived_views();
    reconcile_presentation_capacity_bindings(service_state);
    usize::from(removed_browser.is_some())
}

fn reconcile_presentation_capacity_bindings(service_state: &mut ServiceState) -> usize {
    let Some(mut capacity) = service_state.presentation_capacity.take() else {
        return 0;
    };
    let repaired = super::presentation_capacity::reconcile_authoritative_bindings(
        &mut capacity,
        service_state,
    );
    service_state.presentation_capacity = Some(capacity);
    repaired
}

fn upsert_browser_display_allocation(
    service_state: &mut ServiceState,
    session_id: &str,
    browser: &mut BrowserProcess,
    metadata: Option<&ServiceLaunchMetadata>,
) {
    if browser.host != BrowserHost::RemoteHeaded {
        browser.display_allocation_id = None;
        return;
    }
    let Some(display_isolation) = browser.display_isolation.clone() else {
        return;
    };
    let metadata_display_allocation_ids = metadata
        .into_iter()
        .flat_map(|metadata| metadata.view_streams.iter())
        .filter_map(|stream| stream.display_allocation_id.clone())
        .collect::<BTreeSet<_>>();
    let metadata_display_allocation_id = (metadata_display_allocation_ids.len() == 1)
        .then(|| metadata_display_allocation_ids.into_iter().next())
        .flatten();
    let allocation_id = metadata_display_allocation_id
        .or_else(|| browser.display_allocation_id.clone())
        .unwrap_or_else(|| {
            display_allocation_id_for_browser(
                session_id,
                &display_isolation,
                browser.display_name.as_deref(),
            )
        });
    let now = current_timestamp();
    let allocation = service_state
        .display_allocations
        .entry(allocation_id.clone())
        .or_insert_with(|| DisplayAllocation {
            id: allocation_id.clone(),
            boot_epoch: crate::process_identity::current_boot_epoch(),
            display_isolation: display_isolation.clone(),
            created_at: Some(now.clone()),
            ..DisplayAllocation::default()
        });
    allocation.display_name = browser.display_name.clone();
    allocation.boot_epoch = crate::process_identity::current_boot_epoch();
    allocation.display_isolation = display_isolation;
    allocation.owner_browser_id = Some(browser.id.clone());
    allocation.owner_session_id = Some(session_id.to_string());
    allocation.profile_id = browser.profile_id.clone();
    allocation.browser_build = metadata
        .and_then(|metadata| metadata.browser_capability_launch.as_ref())
        .and_then(|launch| launch.get("browserBuild"))
        .and_then(|value| value.as_str())
        .map(str::to_string);
    allocation.host = Some(browser.host);
    allocation.state = match browser.health {
        BrowserHealth::Ready => "ready",
        BrowserHealth::ProcessExited => "orphaned",
        _ => "allocating",
    }
    .to_string();
    allocation.pid_hints = browser
        .pid
        .map(|pid| serde_json::json!({ "browserPid": pid }));
    allocation.updated_at = Some(now);
    browser.display_allocation_id = Some(allocation_id.clone());
    for stream in &mut browser.view_streams {
        if stream.display_allocation_id.is_none() {
            stream.display_allocation_id = Some(allocation_id.clone());
        }
    }
}

fn display_allocation_id_for_browser(
    session_id: &str,
    display_isolation: &str,
    display_name: Option<&str>,
) -> String {
    let scope = match display_isolation {
        "private_virtual_display" => format!("session:{}", session_id),
        "shared_display" | "ambient_display" => display_name.unwrap_or(session_id).to_string(),
        _ => session_id.to_string(),
    };
    format!(
        "display:{}:{}",
        display_isolation,
        scope
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect::<String>()
            .trim_matches('-')
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn persist_current_browser_stale_health_in_repository(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    pid: Option<u32>,
    cdp_endpoint: Option<String>,
    policy_config: BrowserRecoveryPolicyConfig,
    health: BrowserHealth,
    reason_kind: BrowserRecoveryReasonKind,
    last_error: String,
    event_details: Option<Value>,
) -> BrowserRecoveryPersistence {
    let boot_epoch = crate::process_identity::current_boot_epoch();
    repository
        .mutate(|service_state| {
            let id = service_browser_id_for_session(session_id);
            let previous = service_state.browsers.get(&id).cloned();
            let mut browser = stale_browser_process_record(
                &id,
                session_id,
                previous.as_ref(),
                pid,
                cdp_endpoint.clone(),
                health,
                last_error.clone(),
                boot_epoch.clone(),
            );
            let observation_details =
                browser_health_observation_details(&browser, event_details.clone());
            apply_browser_health_observation(&mut browser, Some(&observation_details));
            record_browser_health_changed_event_with_details(
                service_state,
                &id,
                previous.as_ref(),
                &browser,
                event_details.clone(),
            );
            let policy = recovery_policy_for_next_attempt(service_state, &id, policy_config);
            if policy.retry_budget_exceeded {
                let faulted_error = format!(
                    "Browser recovery retry budget exceeded after {} attempts; next retry delay {} ms",
                    policy.retry_budget, policy.next_retry_delay_ms
                );
                let mut faulted = BrowserProcess {
                    health: BrowserHealth::Faulted,
                    last_error: Some(faulted_error.clone()),
                    ..browser.clone()
                };
                let observation_details = browser_health_observation_details(&faulted, None);
                apply_browser_health_observation(&mut faulted, Some(&observation_details));
                record_browser_health_changed_event(service_state, &id, Some(&browser), &faulted);
                service_state.browsers.insert(id, faulted);
                return Ok(BrowserRecoveryPersistence::Blocked(faulted_error));
            }
            record_browser_recovery_started_event_with_details(
                service_state,
                &id,
                &browser,
                reason_kind,
                &last_error,
                Some(policy),
                event_details.clone(),
            );
            service_state.browsers.insert(id, browser);
            Ok(BrowserRecoveryPersistence::Recorded)
        })
        .unwrap_or(BrowserRecoveryPersistence::NotRecorded)
}

pub(crate) fn persist_browser_recovery_started_in_repository(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    policy_config: BrowserRecoveryPolicyConfig,
    reason: &str,
) -> BrowserRecoveryPersistence {
    repository
        .mutate(|service_state| {
            let id = service_browser_id_for_session(session_id);
            let historical_event = service_state
                .events
                .iter()
                .rev()
                .find(|event| {
                    event.browser_id.as_deref() == Some(id.as_str())
                        && event.kind == ServiceEventKind::BrowserHealthChanged
                        && event.current_health.is_some_and(|health| {
                            matches!(
                                health,
                                BrowserHealth::Degraded
                                    | BrowserHealth::ProcessExited
                                    | BrowserHealth::CdpDisconnected
                                    | BrowserHealth::Unreachable
                                    | BrowserHealth::Faulted
                            )
                        })
                })
                .cloned();
            let browser = service_state.browsers.get(&id).cloned().or_else(|| {
                historical_event.as_ref().map(|event| BrowserProcess {
                    id: id.clone(),
                    health: event.current_health.unwrap_or(BrowserHealth::Unreachable),
                    pid: event
                        .details
                        .as_ref()
                        .and_then(|details| {
                            details
                                .get("processExitPid")
                                .or_else(|| details.get("pid"))
                        })
                        .and_then(|pid| pid.as_u64())
                        .and_then(|pid| u32::try_from(pid).ok()),
                    cdp_endpoint: event
                        .details
                        .as_ref()
                        .and_then(|details| details.get("cdpEndpoint"))
                        .and_then(|endpoint| endpoint.as_str())
                        .map(ToString::to_string),
                    active_session_ids: vec![session_id.to_string()],
                    last_error: event
                        .details
                        .as_ref()
                        .and_then(|details| details.get("currentError"))
                        .and_then(|error| error.as_str())
                        .map(ToString::to_string)
                        .or_else(|| Some(event.message.clone())),
                    ..BrowserProcess::default()
                })
            });
            let Some(browser) = browser else {
                return Ok(BrowserRecoveryPersistence::NotRecorded);
            };
            if !matches!(
                browser.health,
                BrowserHealth::Degraded
                    | BrowserHealth::ProcessExited
                    | BrowserHealth::CdpDisconnected
                    | BrowserHealth::Unreachable
                    | BrowserHealth::Faulted
            ) {
                return Ok(BrowserRecoveryPersistence::NotRecorded);
            }
            let event_reason = browser.last_error.as_deref().unwrap_or(reason);
            let policy = recovery_policy_for_next_attempt(service_state, &id, policy_config);
            if policy.retry_budget_exceeded {
                let faulted_error = format!(
                    "Browser recovery retry budget exceeded after {} attempts; next retry delay {} ms",
                    policy.retry_budget, policy.next_retry_delay_ms
                );
                let mut faulted = BrowserProcess {
                    health: BrowserHealth::Faulted,
                    last_error: Some(faulted_error.clone()),
                    ..browser.clone()
                };
                let observation_details = browser_health_observation_details(&faulted, None);
                apply_browser_health_observation(&mut faulted, Some(&observation_details));
                record_browser_health_changed_event(service_state, &id, Some(&browser), &faulted);
                service_state.browsers.insert(id, faulted);
                return Ok(BrowserRecoveryPersistence::Blocked(faulted_error));
            }
            record_browser_recovery_started_event(
                service_state,
                &id,
                &browser,
                recovery_reason_kind_for_health(browser.health),
                event_reason,
                Some(policy),
            );
            if !service_state.browsers.contains_key(&id) {
                if let (Some(historical_event), Some(recovery_event)) =
                    (historical_event.as_ref(), service_state.events.last_mut())
                {
                    recovery_event.profile_id = historical_event.profile_id.clone();
                    recovery_event.session_id = historical_event
                        .session_id
                        .clone()
                        .or_else(|| Some(session_id.to_string()));
                    recovery_event.service_name = historical_event.service_name.clone();
                    recovery_event.agent_name = historical_event.agent_name.clone();
                    recovery_event.task_name = historical_event.task_name.clone();
                }
                service_state.browsers.insert(id, browser);
            }
            Ok(BrowserRecoveryPersistence::Recorded)
        })
        .unwrap_or(BrowserRecoveryPersistence::NotRecorded)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stale_browser_process_record(
    id: &str,
    session_id: &str,
    previous: Option<&BrowserProcess>,
    pid: Option<u32>,
    cdp_endpoint: Option<String>,
    health: BrowserHealth,
    last_error: String,
    boot_epoch: Option<String>,
) -> BrowserProcess {
    let mut browser = BrowserProcess {
        id: id.to_string(),
        boot_epoch,
        profile_id: previous.and_then(|browser| browser.profile_id.clone()),
        host: previous
            .map(|browser| browser.host)
            .unwrap_or(BrowserHost::AttachedExisting),
        health,
        display_isolation: previous.and_then(|browser| browser.display_isolation.clone()),
        display_name: previous.and_then(|browser| browser.display_name.clone()),
        display_allocation_id: previous.and_then(|browser| browser.display_allocation_id.clone()),
        pid,
        cdp_endpoint,
        view_streams: previous
            .map(|browser| browser.view_streams.clone())
            .unwrap_or_default(),
        active_session_ids: vec![session_id.to_string()],
        tab_handles: previous
            .map(|browser| browser.tab_handles.clone())
            .unwrap_or_default(),
        last_error: Some(last_error),
        last_health_observation: None,
        attachability: None,
        record_provenance: previous.and_then(|browser| browser.record_provenance.clone()),
    };
    mark_cdp_screencast_streams_unavailable(&mut browser, "browser_not_ready", health);
    browser
}

pub(crate) fn close_health_from_outcome(
    outcome: Option<&BrowserShutdownOutcome>,
) -> (BrowserHealth, Option<String>) {
    let Some(outcome) = outcome else {
        return (BrowserHealth::NotStarted, None);
    };
    if outcome.os_degraded_possible() {
        return (
            BrowserHealth::Faulted,
            Some(format!(
                "Force kill failed; OS may be degraded. {}",
                outcome.errors.join("; ")
            )),
        );
    }
    if outcome.browser_degraded() {
        return (
            BrowserHealth::Degraded,
            Some(format!(
                "Polite browser close failed; force kill was required. {}",
                outcome.errors.join("; ")
            )),
        );
    }
    (BrowserHealth::NotStarted, None)
}

fn release_browser_display_allocation_after_close(
    service_state: &mut ServiceState,
    browser: &BrowserProcess,
    session_id: &str,
    outcome: Option<&BrowserShutdownOutcome>,
) {
    let (state, failure_class) = match outcome {
        Some(outcome) if outcome.os_degraded_possible() => {
            ("degraded", "browser_shutdown_force_kill_failed")
        }
        Some(outcome) if outcome.browser_degraded() => ("degraded", "browser_shutdown_degraded"),
        _ => ("released", "operator_requested_close"),
    };
    let now = current_timestamp();
    let mut display_allocation_ids = BTreeSet::new();
    if let Some(display_allocation_id) = browser.display_allocation_id.as_ref() {
        display_allocation_ids.insert(display_allocation_id.clone());
    }
    display_allocation_ids.extend(
        service_state
            .display_allocations
            .iter()
            .filter(|(_id, allocation)| {
                allocation.owner_browser_id.as_deref() == Some(browser.id.as_str())
                    || allocation.owner_session_id.as_deref() == Some(session_id)
            })
            .map(|(id, _allocation)| id.clone()),
    );

    for display_allocation_id in display_allocation_ids {
        release_one_browser_display_allocation_after_close(
            service_state,
            browser,
            session_id,
            &display_allocation_id,
            state,
            failure_class,
            &now,
        );
    }
}

fn release_one_browser_display_allocation_after_close(
    service_state: &mut ServiceState,
    browser: &BrowserProcess,
    session_id: &str,
    display_allocation_id: &str,
    state: &str,
    failure_class: &str,
    now: &str,
) {
    let referenced_route_ids = service_state
        .remote_view_routes
        .iter()
        .filter(|(_id, route)| {
            route.display_allocation_id.as_deref() == Some(display_allocation_id)
                && (route.browser_id.as_deref() == Some(browser.id.as_str())
                    || route.session_id.as_deref() == Some(session_id))
        })
        .map(|(id, _route)| id.clone())
        .collect::<Vec<_>>();
    let route_ids = {
        let Some(allocation) = service_state
            .display_allocations
            .get_mut(display_allocation_id)
        else {
            return;
        };
        if allocation.owner_browser_id.as_deref() != Some(browser.id.as_str())
            || allocation.owner_session_id.as_deref() != Some(session_id)
        {
            return;
        }

        let mut route_ids = allocation
            .route_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        route_ids.extend(referenced_route_ids);
        allocation.state = state.to_string();
        allocation.updated_at = Some(now.to_string());
        allocation.readiness = Some(serde_json::json!({
            "state": state,
            "reason": "operator_requested_close",
            "failureClass": failure_class,
            "updatedAt": now,
        }));
        if state == "released" {
            allocation.route_ids.clear();
        }
        route_ids.into_iter().collect::<Vec<_>>()
    };
    if state == "released" {
        for route_id in route_ids {
            let clears_controller =
                service_state
                    .remote_view_routes
                    .get(&route_id)
                    .is_some_and(|route| {
                        route.display_allocation_id.as_deref() == Some(display_allocation_id)
                            && route.browser_id.as_deref() == Some(browser.id.as_str())
                            && route.controller_lease_id.is_some()
                    });
            if clears_controller {
                advance_route_controller_authority(service_state, &route_id, None)
                    .expect("route was resolved before controller cleanup");
            }
            if let Some(route) = service_state.remote_view_routes.get_mut(&route_id) {
                if route.display_allocation_id.as_deref() == Some(display_allocation_id)
                    && route.browser_id.as_deref() == Some(browser.id.as_str())
                {
                    route.state = "released".to_string();
                    route.last_provider_event =
                        Some("route_released_after_browser_close".to_string());
                    route.viewer_lease_ids.clear();
                    route.readiness = Some(serde_json::json!({
                        "state": "released",
                        "reason": "browser_closed",
                        "updatedAt": now,
                    }));
                }
            }
            for entry in service_state.route_pool.values_mut() {
                if entry.current_route_allocation_id.as_deref() == Some(route_id.as_str()) {
                    entry.state = "available".to_string();
                    entry.current_route_allocation_id = None;
                }
            }
        }
    }
}

pub(crate) fn persist_closed_browser_health_in_repository(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    outcome: Option<&BrowserShutdownOutcome>,
) -> Result<(), String> {
    persist_closed_browser_health_with_context(repository, session_id, outcome, false)
}

pub(crate) fn persist_recovery_closed_browser_health_in_repository(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    outcome: Option<&BrowserShutdownOutcome>,
) -> Result<(), String> {
    persist_closed_browser_health_with_context(repository, session_id, outcome, true)
}

fn persist_closed_browser_health_with_context(
    repository: &impl ServiceStateRepository,
    session_id: &str,
    outcome: Option<&BrowserShutdownOutcome>,
    preserve_registered_work: bool,
) -> Result<(), String> {
    let snapshot = repository.load_snapshot()?;
    let browser_id = service_browser_id_for_session(session_id);
    let _controller_mutations = snapshot
        .remote_view_routes
        .values()
        .filter(|route| {
            route.controller_lease_id.is_some()
                && (route.browser_id.as_deref() == Some(browser_id.as_str())
                    || route.session_id.as_deref() == Some(session_id))
        })
        .map(|route| begin_service_controller_mutation(&snapshot, &route.id))
        .collect::<Result<Vec<_>, _>>()?;
    let observed_at = current_timestamp();
    let boot_epoch = crate::process_identity::current_boot_epoch();
    repository.mutate(|service_state| {
        let id = service_browser_id_for_session(session_id);
        let previous = service_state.browsers.get(&id).cloned();
        let preserve_registered_crash_continuity = preserve_registered_work
            && crate::native::service_principal::authenticated_session_work_authority(
                service_state,
                session_id,
                &observed_at,
            )
            .is_some();
        if preserve_registered_crash_continuity {
            return Ok(());
        }
        let host = previous
            .as_ref()
            .map(|browser| browser.host)
            .unwrap_or(BrowserHost::LocalHeaded);
        let (health, last_error) = close_health_from_outcome(outcome);
        let mut browser = BrowserProcess {
            id: id.clone(),
            profile_id: previous
                .as_ref()
                .and_then(|browser| browser.profile_id.clone()),
            host,
            health,
            display_isolation: previous
                .as_ref()
                .and_then(|browser| browser.display_isolation.clone()),
            display_name: previous
                .as_ref()
                .and_then(|browser| browser.display_name.clone()),
            display_allocation_id: previous
                .as_ref()
                .and_then(|browser| browser.display_allocation_id.clone()),
            last_error,
            view_streams: previous
                .as_ref()
                .map(|browser| browser.view_streams.clone())
                .unwrap_or_default(),
            active_session_ids: vec![session_id.to_string()],
            ..BrowserProcess::default()
        };
        mark_cdp_screencast_streams_unavailable(&mut browser, "operator_requested_close", health);
        let shutdown_details = outcome.map(|outcome| {
            let failure_class = if outcome.os_degraded_possible() {
                "browser_shutdown_force_kill_failed"
            } else if outcome.browser_degraded() {
                "browser_shutdown_degraded"
            } else {
                "operator_requested_close"
            };
            serde_json::json!({
                "shutdownReasonKind": BrowserRecoveryReasonKind::OperatorRequestedClose.as_str(),
                "processExitCause": BrowserProcessExitCause::OperatorRequestedClose.as_str(),
                "failureClass": failure_class,
                "shutdownRequested": true,
                "politeCloseAttempted": outcome.polite_close_attempted,
                "politeCloseSucceeded": outcome.polite_close_succeeded,
                "politeCloseFailed": outcome.polite_close_failed,
                "forceKillAttempted": outcome.force_kill_attempted,
                "forceKillSucceeded": outcome.force_kill_succeeded,
                "forceKillFailed": outcome.force_kill_failed,
            })
        });
        if let Some(details) = shutdown_details.as_ref() {
            let observation_details =
                browser_health_observation_details(&browser, Some(details.clone()));
            apply_browser_health_observation(&mut browser, Some(&observation_details));
        } else {
            let observation_details = browser_health_observation_details(&browser, None);
            apply_browser_health_observation(&mut browser, Some(&observation_details));
        }
        record_browser_health_changed_event_with_details(
            service_state,
            &id,
            previous.as_ref(),
            &browser,
            shutdown_details,
        );
        release_browser_display_allocation_after_close(
            service_state,
            &browser,
            session_id,
            outcome,
        );
        if let Some(session) = service_state.sessions.get_mut(session_id) {
            session.lease = LeaseState::Released;
            session.last_lease_observed_at = Some(observed_at.clone());
            session.boot_epoch = boot_epoch.clone();
            session.profile_lease_conflict_session_ids.clear();
        }
        // A duplicate close callback can arrive after terminal cleanup removed
        // the operational row. Keep its failure event, but do not recreate a
        // profile-less browser with an active session from that stale callback.
        // Uncertain process cleanup must still retain its degraded obligation.
        let removed_terminal_owner = previous.is_none()
            && !service_state.sessions.contains_key(session_id)
            && !service_state.browser_process_identities.contains_key(&id)
            && outcome.is_some_and(|outcome| !outcome.os_degraded_possible())
            && service_state
                .runtime_owner_registry
                .lifecycle_records()
                .get(&id)
                .is_some_and(|lifecycle| {
                    use crate::runtime_owner_transfer::{
                        CleanupObligationState, RuntimeLaneLifecycleState,
                    };
                    lifecycle.logical_browser_id == id
                        && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Terminal
                        && lifecycle.cleanup_obligation_state == CleanupObligationState::Satisfied
                        && lifecycle
                            .terminal_evidence
                            .iter()
                            .any(|evidence| evidence == "exact_process_exited")
                        && lifecycle
                            .terminal_evidence
                            .iter()
                            .any(|evidence| evidence == "profile_lock_released")
                        && outcome
                            .and_then(|outcome| outcome.pid)
                            .is_none_or(|pid| lifecycle.process_group_id == Some(pid))
                        && service_state
                            .runtime_owner_registry
                            .owner(&lifecycle.profile_identity_digest)
                            .is_some_and(|owner| {
                                owner.browser_id == id
                                    && owner.daemon_session_route == session_id
                                    && owner.owner_generation == lifecycle.owner_generation
                                    && owner.pending_transfer.is_none()
                            })
                });
        if removed_terminal_owner {
            push_service_event(
                service_state,
                ServiceEvent {
                    kind: ServiceEventKind::BrowserHealthChanged,
                    message: "Late close failure retained without recreating a terminal browser"
                        .to_string(),
                    browser_id: Some(id.clone()),
                    current_health: Some(health),
                    details: Some(serde_json::json!({
                        "operationalRecordRecreated": false,
                        "terminalEvidencePreserved": true,
                        "lateCloseObservation": browser.last_health_observation,
                    })),
                    ..new_service_event()
                },
            );
        }
        if health == BrowserHealth::NotStarted {
            remove_browser_operational_record(service_state, &id, Some(session_id));
        } else if !removed_terminal_owner {
            service_state.browsers.insert(id, browser);
        }
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn retry_persisted_service_browser_in_repository(
    repository: &impl ServiceStateRepository,
    browser_id: &str,
    timestamp: &str,
    actor: &str,
    note: Option<&str>,
    service_name: Option<&str>,
    agent_name: Option<&str>,
    task_name: Option<&str>,
) -> Result<(BrowserProcess, Option<ServiceIncident>), String> {
    repository
        .mutate(|state| {
            retry_service_browser_in_state(
                state,
                browser_id,
                timestamp,
                actor,
                note,
                service_name,
                agent_name,
                task_name,
            )
        })
        .map_err(|err| {
            if err.starts_with("Failed to") || err.starts_with("Invalid service state") {
                format!("Unable to load service state: {}", err)
            } else {
                err
            }
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn retry_service_browser_in_state(
    state: &mut ServiceState,
    browser_id: &str,
    timestamp: &str,
    actor: &str,
    note: Option<&str>,
    service_name: Option<&str>,
    agent_name: Option<&str>,
    task_name: Option<&str>,
) -> Result<(BrowserProcess, Option<ServiceIncident>), String> {
    enable_service_browser_retry_in_state(
        state,
        browser_id,
        timestamp,
        actor,
        note,
        service_name,
        agent_name,
        task_name,
        BrowserHealth::Faulted,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn retry_degraded_service_browser_in_state(
    state: &mut ServiceState,
    browser_id: &str,
    timestamp: &str,
    actor: &str,
    note: Option<&str>,
    service_name: Option<&str>,
    agent_name: Option<&str>,
    task_name: Option<&str>,
) -> Result<(BrowserProcess, Option<ServiceIncident>), String> {
    enable_service_browser_retry_in_state(
        state,
        browser_id,
        timestamp,
        actor,
        note,
        service_name,
        agent_name,
        task_name,
        BrowserHealth::Degraded,
    )
}

#[allow(clippy::too_many_arguments)]
fn enable_service_browser_retry_in_state(
    state: &mut ServiceState,
    browser_id: &str,
    timestamp: &str,
    actor: &str,
    note: Option<&str>,
    service_name: Option<&str>,
    agent_name: Option<&str>,
    task_name: Option<&str>,
    expected_health: BrowserHealth,
) -> Result<(BrowserProcess, Option<ServiceIncident>), String> {
    let previous = state
        .browsers
        .get(browser_id)
        .cloned()
        .ok_or_else(|| format!("Service browser not found: {}", browser_id))?;
    if previous.health != expected_health {
        return Err(format!(
            "Service browser {} is not {}; current health is {}",
            browser_id,
            service_browser_health_name(expected_health),
            service_browser_health_name(previous.health)
        ));
    }

    let mut retryable = previous.clone();
    retryable.health = BrowserHealth::ProcessExited;
    retryable.last_error = Some(format!(
        "Browser retry requested by {}; previous {} state: {}",
        actor,
        service_browser_health_name(previous.health),
        previous
            .last_error
            .as_deref()
            .unwrap_or("no prior detail recorded")
    ));
    let observation_details = browser_health_observation_details(&retryable, None);
    apply_browser_health_observation(&mut retryable, Some(&observation_details));
    record_browser_health_changed_event(state, browser_id, Some(&previous), &retryable);
    state
        .browsers
        .insert(browser_id.to_string(), retryable.clone());
    push_service_event(
        state,
        service_browser_recovery_override_event(
            &retryable,
            previous.health,
            timestamp,
            actor,
            note,
            service_name,
            agent_name,
            task_name,
        ),
    );
    state.refresh_derived_views();
    let incident = state
        .incidents
        .iter()
        .find(|incident| incident.id == browser_id)
        .cloned();
    Ok((retryable, incident))
}

/// Merge async reconciliation results without clobbering newer state mutations.
///
/// Reconciliation may spend time probing PIDs and CDP endpoints. During that
/// window, queued service commands can append jobs, change config, or record
/// operator events. This merge applies only the fields reconciliation owns.
pub fn merge_reconciled_service_state(
    target: &mut ServiceState,
    before: &ServiceState,
    reconciled: &ServiceState,
) {
    if target.boot_hosts == before.boot_hosts {
        target.boot_hosts = reconciled.boot_hosts.clone();
    }
    if reconciled.control_plane.is_some() {
        target.control_plane = reconciled.control_plane.clone();
    }
    if reconciled.reconciliation.is_some() {
        target.reconciliation = reconciled.reconciliation.clone();
    }
    if reconciled.runtime_owner_registry != before.runtime_owner_registry
        && target.runtime_owner_registry == before.runtime_owner_registry
    {
        target.runtime_owner_registry = reconciled.runtime_owner_registry.clone();
    }
    if reconciled.presentation_capacity != before.presentation_capacity
        && target.presentation_capacity == before.presentation_capacity
    {
        target.presentation_capacity = reconciled.presentation_capacity.clone();
    }

    // A seeding browser can be relaunched or its record updated while health
    // probes run. Only publish closure of the exact record that was observed.
    for (id, handoff) in &reconciled.profile_seeding_handoffs {
        if before.profile_seeding_handoffs.get(id) != Some(handoff)
            && target.profile_seeding_handoffs.get(id) == before.profile_seeding_handoffs.get(id)
        {
            target
                .profile_seeding_handoffs
                .insert(id.clone(), handoff.clone());
        }
    }

    for (id, reconciled_browser) in &reconciled.browsers {
        match target.browsers.get_mut(id) {
            Some(target_browser) => {
                target_browser.health = reconciled_browser.health;
                target_browser.last_error = reconciled_browser.last_error.clone();
                target_browser.last_health_observation =
                    reconciled_browser.last_health_observation.clone();
            }
            None => {
                target
                    .browsers
                    .insert(id.clone(), reconciled_browser.clone());
            }
        }
    }
    for id in before.browsers.keys() {
        if reconciled.browsers.contains_key(id) {
            continue;
        }
        let should_remove = target
            .browsers
            .get(id)
            .zip(before.browsers.get(id))
            .is_some_and(|(target_browser, before_browser)| target_browser == before_browser);
        if should_remove {
            target.browsers.remove(id);
            let identity_unchanged = target.browser_process_identities.get(id)
                == before.browser_process_identities.get(id);
            if identity_unchanged {
                target.browser_process_identities.remove(id);
            }
        }
    }

    for (id, reconciled_tab) in &reconciled.tabs {
        // CDP observations cannot overwrite custody granted or narrowed while
        // the probe was in flight, nor resurrect a concurrently removed tab.
        // Preserve the newer record; a subsequent probe can refresh its view.
        let owner_registered_during_observation =
            !before.browsers.contains_key(&reconciled_tab.browser_id)
                && target.browsers.contains_key(&reconciled_tab.browser_id);
        if target.tabs.get(id) == before.tabs.get(id) && !owner_registered_during_observation {
            target.tabs.insert(id.clone(), reconciled_tab.clone());
        }
    }
    for id in before.tabs.keys() {
        if reconciled.tabs.contains_key(id) {
            continue;
        }
        let should_remove = target
            .tabs
            .get(id)
            .zip(before.tabs.get(id))
            .is_some_and(|(target_tab, before_tab)| target_tab == before_tab);
        if should_remove {
            target.tabs.remove(id);
        }
    }

    for (id, reconciled_session) in &reconciled.sessions {
        let lease_changed_after_reconcile_started = before
            .sessions
            .get(id)
            .zip(target.sessions.get(id))
            .is_some_and(|(before_session, target_session)| {
                target_session.lease != before_session.lease
                    || target_session.browser_ids != before_session.browser_ids
                    || target_session.expires_at != before_session.expires_at
                    || target_session.last_lease_observed_at
                        != before_session.last_lease_observed_at
            });
        let target_session = target
            .sessions
            .entry(id.clone())
            .or_insert_with(|| reconciled_session.clone());
        target_session.browser_ids = reconciled_session.browser_ids.clone();
        target_session.tab_ids = reconciled_session.tab_ids.clone();
        if !lease_changed_after_reconcile_started {
            target_session.lease = reconciled_session.lease;
            target_session.last_lease_observed_at =
                reconciled_session.last_lease_observed_at.clone();
        }
    }
    let inactive_session_ids = target
        .sessions
        .iter()
        .filter(|(_, session)| matches!(session.lease, LeaseState::Released | LeaseState::Expired))
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    let ready_owner_routes = target
        .runtime_owner_registry
        .owners()
        .values()
        .filter(|owner| {
            owner.state == crate::runtime_owner_transfer::ProfileOwnerState::Ready
                && owner.pending_transfer.is_none()
        })
        .map(|owner| (owner.browser_id.clone(), owner.daemon_session_route.clone()))
        .collect::<BTreeSet<_>>();
    for browser in target.browsers.values_mut() {
        // A work lease may expire while its daemon route still owns the live
        // browser generation. Keep that exact bidirectional routing edge until
        // lifecycle authority moves or ceases to be ready; otherwise a later
        // retained-browser request selects the owner route but fails identity
        // admission because only the session-to-browser edge survives.
        browser.active_session_ids.retain(|session_id| {
            !inactive_session_ids.contains(session_id)
                || ready_owner_routes
                    .iter()
                    .any(|(owner_browser_id, owner_session_id)| {
                        owner_browser_id == &browser.id && owner_session_id == session_id
                    })
        });
    }
    for (browser_id, session_id) in &ready_owner_routes {
        let exact_live_owner_projection = target
            .browsers
            .get(browser_id)
            .zip(target.sessions.get(session_id))
            .is_some_and(|(browser, session)| {
                browser.health == BrowserHealth::Ready
                    && (browser.pid.is_some() || browser.cdp_endpoint.is_some())
                    && browser.profile_id.is_some()
                    && browser.profile_id == session.profile_id
                    && session.browser_ids.len() == 1
                    && session.browser_ids.first() == Some(browser_id)
            });
        if !exact_live_owner_projection {
            continue;
        }
        let browser = target
            .browsers
            .get_mut(browser_id)
            .expect("exact owner browser was just observed");
        if !browser.active_session_ids.contains(session_id) {
            browser.active_session_ids.push(session_id.clone());
            browser.active_session_ids.sort();
        }
    }
    for id in before.sessions.keys() {
        if reconciled.sessions.contains_key(id) {
            continue;
        }
        let should_remove = target
            .sessions
            .get(id)
            .zip(before.sessions.get(id))
            .is_some_and(|(target_session, before_session)| target_session == before_session);
        if should_remove {
            target.sessions.remove(id);
        }
    }

    for (id, reconciled_lease) in &reconciled.remote_view_acquisition_leases {
        if before.remote_view_acquisition_leases.get(id) == Some(reconciled_lease) {
            continue;
        }
        let unchanged_after_reconcile_started = target.remote_view_acquisition_leases.get(id)
            == before.remote_view_acquisition_leases.get(id);
        if unchanged_after_reconcile_started {
            target
                .remote_view_acquisition_leases
                .insert(id.clone(), reconciled_lease.clone());
        }
    }

    for (id, reconciled_job) in &reconciled.jobs {
        let job_unchanged_after_reconcile_started = target
            .jobs
            .get(id)
            .zip(before.jobs.get(id))
            .is_some_and(|(target_job, before_job)| target_job == before_job);
        if job_unchanged_after_reconcile_started
            && target.job_execution_workers.get(id) == before.job_execution_workers.get(id)
            && before.jobs.get(id) != Some(reconciled_job)
        {
            target.jobs.insert(id.clone(), reconciled_job.clone());
        }
    }

    // Probes run outside the repository lock. A newer reservation, checkout,
    // finalization or release owns the whole display/route record. Mixing stale
    // health with newer custody can orphan a successfully completed acquisition.
    // Defer that record to the next fresh probe instead of overwriting it.
    for (id, reconciled_allocation) in &reconciled.display_allocations {
        if target.display_allocations.get(id) == before.display_allocations.get(id) {
            target
                .display_allocations
                .insert(id.clone(), reconciled_allocation.clone());
        }
    }

    for (id, reconciled_route) in &reconciled.remote_view_routes {
        if target.remote_view_routes.get(id) == before.remote_view_routes.get(id) {
            target
                .remote_view_routes
                .insert(id.clone(), reconciled_route.clone());
        }
    }

    for (id, reconciled_lease) in &reconciled.viewer_leases {
        if target.viewer_leases.get(id) == before.viewer_leases.get(id) {
            target
                .viewer_leases
                .insert(id.clone(), reconciled_lease.clone());
        }
    }

    for (id, reconciled_pool_entry) in &reconciled.route_pool {
        let target_lease_changed_after_reconcile_started = before
            .route_pool
            .get(id)
            .zip(target.route_pool.get(id))
            .is_some_and(|(before_entry, target_entry)| {
                target_entry.state != before_entry.state
                    || target_entry.current_route_allocation_id
                        != before_entry.current_route_allocation_id
            });
        if target_lease_changed_after_reconcile_started {
            continue;
        }
        target
            .route_pool
            .insert(id.clone(), reconciled_pool_entry.clone());
    }

    let before_event_ids = before
        .events
        .iter()
        .map(|event| event.id.clone())
        .collect::<BTreeSet<_>>();
    let mut target_event_ids = target
        .events
        .iter()
        .map(|event| event.id.clone())
        .collect::<BTreeSet<_>>();
    for event in &reconciled.events {
        if before_event_ids.contains(&event.id) || target_event_ids.contains(&event.id) {
            continue;
        }
        if let Some(details) = event.details.as_ref() {
            if let Some(job_id) = details.get("jobId").and_then(Value::as_str) {
                if event.kind == ServiceEventKind::JobTerminal
                    && details.get("recovery").is_some()
                    && (target.jobs.get(job_id) != reconciled.jobs.get(job_id)
                        || target.job_execution_workers.get(job_id)
                            != before.job_execution_workers.get(job_id))
                {
                    continue;
                }
            }
        }
        target_event_ids.insert(event.id.clone());
        push_service_event(target, event.clone());
    }

    target.refresh_derived_views();
}

pub async fn refresh_persisted_browser_health(state: &mut ServiceState) {
    let boot_scope = BootScope::observe(state);
    let process_identities = &state.browser_process_identities;
    for browser in state.browsers.values_mut() {
        if !boot_scope.requires_boot_verification(browser.boot_epoch.as_deref()) {
            refresh_browser_record_health(browser, process_identities.get(&browser.id)).await;
        }
    }
}

fn service_browser_process_assessment(
    identity: Option<&ServiceBrowserProcessIdentity>,
    pid: u32,
) -> Option<crate::process_identity::RuntimeProcessAssessment> {
    let observation = crate::process_identity::observe_process(pid);
    if let Some(identity) = identity {
        return Some(crate::process_identity::assess_process_ownership(
            Some(&identity.process_identity),
            observation,
            crate::process_identity::LegacyProfileProof::Unproven,
        ));
    }

    // Legacy service-browser rows have no persisted process identity. Missing
    // and failed observations are still authoritative enough to prevent a dead
    // or unobservable PID from remaining modeled as a live browser. A live
    // observed process remains on the legacy endpoint-health path until a new
    // launch persists exact identity evidence.
    match observation {
        crate::process_identity::ProcessObservation::Observed(_) => None,
        observation => Some(crate::process_identity::assess_process_ownership(
            None,
            observation,
            crate::process_identity::LegacyProfileProof::Unproven,
        )),
    }
}

async fn refresh_browser_record_health(
    browser: &mut BrowserProcess,
    process_identity: Option<&ServiceBrowserProcessIdentity>,
) {
    if matches!(
        browser.health,
        BrowserHealth::NotStarted | BrowserHealth::Launching | BrowserHealth::Closing
    ) {
        return;
    }

    let endpoint = browser.cdp_endpoint.clone();
    if let Some(pid) = browser.pid {
        let Some(assessment) = service_browser_process_assessment(process_identity, pid) else {
            return refresh_browser_endpoint_health(browser, endpoint.as_deref()).await;
        };
        let ownership = assessment.ownership;
        if matches!(
            ownership,
            crate::process_identity::RuntimeProcessOwnership::Missing
                | crate::process_identity::RuntimeProcessOwnership::ReusedUnrelated
        ) {
            browser.health = BrowserHealth::ProcessExited;
            let identity_mismatch =
                ownership == crate::process_identity::RuntimeProcessOwnership::ReusedUnrelated;
            browser.last_error = Some(if identity_mismatch {
                format!(
                    "Recorded browser PID {} belongs to a different live process",
                    pid
                )
            } else {
                format!("Recorded browser PID {} is no longer running", pid)
            });
            let details = serde_json::json!({
                "currentReasonKind": recovery_reason_kind_for_health(browser.health).as_str(),
                "failureClass": if identity_mismatch { "browser_process_identity_mismatch" } else { "browser_process_exited" },
                "processExitCause": BrowserProcessExitCause::UnexpectedProcessExit.as_str(),
                "processExitDetection": "persisted_process_identity",
                "processExitPid": pid,
            });
            apply_browser_health_observation(browser, Some(&details));
            return;
        }
        if ownership == crate::process_identity::RuntimeProcessOwnership::AmbiguousLegacyBrowser {
            browser.health = BrowserHealth::Degraded;
            browser.last_error = Some(format!(
                "Recorded browser PID {} is live but process ownership is ambiguous ({})",
                pid, assessment.reason
            ));
            let details = serde_json::json!({
                "currentReasonKind": recovery_reason_kind_for_health(browser.health).as_str(),
                "failureClass": "browser_process_identity_ambiguous",
                "processExitDetection": "persisted_process_identity",
                "processExitPid": pid,
                "processIdentityAssessmentReason": assessment.reason,
                "processObservationFailure": match &assessment.observation {
                    crate::process_identity::ProcessObservation::Failed { reason } => Some(reason.as_str()),
                    _ => None,
                },
                "effectState": "no_effect",
                "recourse": "inspect_process_observation_before_retry",
            });
            apply_browser_health_observation(browser, Some(&details));
            return;
        }
        if ownership == crate::process_identity::RuntimeProcessOwnership::MatchingBrowser
            && endpoint.is_none()
            && browser
                .last_health_observation
                .as_ref()
                .and_then(|observation| observation.failure_class.as_deref())
                == Some("browser_process_identity_ambiguous")
        {
            browser.health = BrowserHealth::Ready;
            browser.last_error = None;
            browser.last_health_observation = None;
            return;
        }
    }

    refresh_browser_endpoint_health(browser, endpoint.as_deref()).await;
}

async fn refresh_browser_endpoint_health(browser: &mut BrowserProcess, endpoint: Option<&str>) {
    let endpoint_reachable = if let Some(endpoint) = endpoint {
        cdp_endpoint_reachable(endpoint).await
    } else {
        false
    };
    if let Some(endpoint) = endpoint {
        if endpoint_reachable {
            browser.health = BrowserHealth::Ready;
            browser.last_error = None;
            browser.last_health_observation = None;
        } else if browser.pid.is_some() {
            browser.health = BrowserHealth::CdpDisconnected;
            browser.last_error = Some(format!("CDP endpoint is unreachable: {}", endpoint));
            let details = serde_json::json!({
                "currentReasonKind": recovery_reason_kind_for_health(browser.health).as_str(),
                "failureClass": "cdp_unresponsive",
                "cdpProbe": "Browser.getVersion",
                "cdpEndpoint": endpoint,
            });
            apply_browser_health_observation(browser, Some(&details));
        } else {
            browser.health = BrowserHealth::Unreachable;
            browser.last_error = Some(format!("CDP endpoint is unreachable: {}", endpoint));
            let details = serde_json::json!({
                "currentReasonKind": recovery_reason_kind_for_health(browser.health).as_str(),
                "failureClass": "cdp_endpoint_unreachable",
                "cdpProbe": "Browser.getVersion",
                "cdpEndpoint": endpoint,
            });
            apply_browser_health_observation(browser, Some(&details));
        }
    }
}

async fn reconcile_live_browser_targets(state: &mut ServiceState, boot_scope: &BootScope) {
    // Missing owners cannot be visited by the per-browser target census. Retire
    // only their live projections; keep identity and history without CDP effects.
    for tab in state.tabs.values_mut() {
        if !state.browsers.contains_key(&tab.browser_id)
            && !matches!(tab.lifecycle, TabLifecycle::Closed | TabLifecycle::Crashed)
        {
            tab.lifecycle = TabLifecycle::Closed;
        }
    }
    let browser_records = state
        .browsers
        .iter()
        .map(|(id, browser)| (id.clone(), browser.clone()))
        .collect::<Vec<_>>();

    for (browser_id, browser) in browser_records {
        if boot_scope.requires_boot_verification(browser.boot_epoch.as_deref())
            && !is_retired_browser(&browser)
        {
            continue;
        }
        if browser.health != BrowserHealth::Ready {
            close_browser_tabs(state, &browser_id);
            continue;
        }
        let Some(endpoint) = browser.cdp_endpoint.as_deref() else {
            close_browser_tabs(state, &browser_id);
            continue;
        };
        let targets = match fetch_cdp_targets(endpoint).await {
            Ok(targets) => targets,
            Err(err) => {
                if let Some(browser) = state.browsers.get_mut(&browser_id) {
                    browser.health = BrowserHealth::Degraded;
                    browser.last_error = Some(err.clone());
                    let details = serde_json::json!({
                        "currentReasonKind": recovery_reason_kind_for_health(browser.health).as_str(),
                        "failureClass": "target_discovery_failed",
                        "cdpProbe": "/json/list",
                        "cdpEndpoint": endpoint,
                    });
                    apply_browser_health_observation(browser, Some(&details));
                }
                close_browser_tabs(state, &browser_id);
                continue;
            }
        };
        reconcile_browser_targets(state, &browser_id, &browser, targets);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RemoteViewReconcileRepair {
    pub unavailable_route_pool_entries: usize,
    pub restored_route_pool_entries: usize,
    pub released_route_pool_entries: usize,
    pub orphaned_display_allocations: usize,
    pub orphaned_routes: usize,
    pub released_viewer_leases: usize,
    pub expired_viewer_leases: usize,
    pub cleared_controller_leases: usize,
    pub completed_acquisition_rollbacks: usize,
}

impl RemoteViewReconcileRepair {
    pub fn to_json(self) -> serde_json::Value {
        json!({
            "unavailableRoutePoolEntries": self.unavailable_route_pool_entries,
            "restoredRoutePoolEntries": self.restored_route_pool_entries,
            "releasedRoutePoolEntries": self.released_route_pool_entries,
            "orphanedDisplayAllocations": self.orphaned_display_allocations,
            "orphanedRoutes": self.orphaned_routes,
            "releasedViewerLeases": self.released_viewer_leases,
            "expiredViewerLeases": self.expired_viewer_leases,
            "clearedControllerLeases": self.cleared_controller_leases,
            "completedAcquisitionRollbacks": self.completed_acquisition_rollbacks,
            "repaired": self.unavailable_route_pool_entries
                + self.restored_route_pool_entries
                + self.released_route_pool_entries
                + self.orphaned_display_allocations
                + self.orphaned_routes
                + self.completed_acquisition_rollbacks,
            "released": self.released_route_pool_entries
                + self.released_viewer_leases
                + self.expired_viewer_leases,
            "skippedUnsafe": 0,
        })
    }
}

fn reconcile_remote_view_state(
    state: &mut ServiceState,
    controller_fence_held: bool,
) -> RemoteViewReconcileRepair {
    reconcile_remote_view_state_with_display_probe(
        state,
        route_display_socket_available,
        controller_fence_held,
    )
}

/// Reconciles retained remote-view state against a current route-display probe.
pub(crate) fn reconcile_remote_view_state_with_display_probe(
    state: &mut ServiceState,
    display_socket_available: impl Fn(&str) -> bool,
    controller_fence_held: bool,
) -> RemoteViewReconcileRepair {
    let now = current_timestamp();
    let boot_scope = BootScope::observe(state);
    let browser_health = state
        .browsers
        .iter()
        .map(|(id, browser)| (id.clone(), browser.health))
        .collect::<BTreeMap<_, _>>();
    let mut repair = RemoteViewReconcileRepair::default();
    // A positively bound acquisition is temporarily pending, not an orphan.
    // Socket and browser-health failures below still invalidate that route.
    let pending_acquisition_routes = state
        .remote_view_routes
        .iter()
        .filter(|(_, route)| {
            super::presentation_inventory::has_current_acquisition_binding(state, route)
        })
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();

    let mut unavailable_route_displays = BTreeMap::new();
    for entry in state.route_pool.values_mut() {
        if entry.provider != ViewStreamProvider::RdpGateway {
            continue;
        }
        let display_name = route_pool_target_string(entry, "displayName");
        let failure_reason = match display_name.as_deref() {
            Some(display_name) if !display_socket_available(display_name) => {
                Some("route_display_socket_missing")
            }
            None => Some("route_display_missing"),
            Some(_) => None,
        };

        if let Some(reason) = failure_reason {
            let route_id = entry
                .current_route_allocation_id
                .clone()
                .unwrap_or_else(|| entry.route_id.clone());
            unavailable_route_displays.insert(
                route_id,
                (
                    entry.id.clone(),
                    display_name
                        .clone()
                        .unwrap_or_else(|| "missing".to_string()),
                    reason.to_string(),
                ),
            );
            let already_unavailable = entry.state == "unavailable"
                && entry.readiness.as_ref().is_some_and(|readiness| {
                    readiness.get("component").and_then(Value::as_str) == Some("route_display")
                        && readiness.get("reason").and_then(Value::as_str) == Some(reason)
                });
            if already_unavailable {
                continue;
            }
            let retained_state = entry.state.clone();
            let retained_readiness = entry.readiness.clone();
            entry.state = "unavailable".to_string();
            entry.readiness = Some(json!({
                "state": "unavailable",
                "component": "route_display",
                "reason": reason,
                "routePoolEntryId": entry.id,
                "displayName": display_name,
                "retainedState": retained_state,
                "retainedReadiness": retained_readiness,
                "updatedAt": now,
            }));
            repair.unavailable_route_pool_entries += 1;
            continue;
        }

        let invalidated_readiness = entry.readiness.as_ref().filter(|readiness| {
            readiness.get("component").and_then(Value::as_str) == Some("route_display")
                && matches!(
                    readiness.get("reason").and_then(Value::as_str),
                    Some("route_display_socket_missing" | "route_display_missing")
                )
        });
        let Some(invalidated_readiness) = invalidated_readiness else {
            continue;
        };
        let retained_readiness = invalidated_readiness.get("retainedReadiness").cloned();
        entry.state = "available".to_string();
        entry.current_route_allocation_id = None;
        entry.readiness = retained_readiness.filter(|value| !value.is_null());
        repair.restored_route_pool_entries += 1;
    }

    for allocation in state.display_allocations.values_mut() {
        if matches!(allocation.state.as_str(), "released" | "failed") {
            continue;
        }
        let Some(owner_browser_id) = allocation.owner_browser_id.as_deref() else {
            continue;
        };
        if browser_health.get(owner_browser_id) == Some(&BrowserHealth::Ready) {
            continue;
        }
        allocation.state = "orphaned".to_string();
        allocation.updated_at = Some(now.clone());
        allocation.last_health_check_at = Some(now.clone());
        allocation.readiness = Some(json!({
            "state": "orphaned",
            "component": "browser_process",
            "reason": "owner_browser_not_ready",
            "browserId": owner_browser_id,
            "browserHealth": browser_health
                .get(owner_browser_id)
                .map(|health| service_browser_health_name(*health))
                .unwrap_or("missing"),
            "updatedAt": now,
        }));
        repair.orphaned_display_allocations += 1;
    }

    let display_states = state
        .display_allocations
        .iter()
        .map(|(id, allocation)| (id.clone(), allocation.state.clone()))
        .collect::<BTreeMap<_, _>>();

    for route in state.remote_view_routes.values_mut() {
        if matches!(route.state.as_str(), "released" | "failed") {
            continue;
        }
        let route_display_problem = unavailable_route_displays.get(&route.id).map(
            |(route_pool_entry_id, display_name, reason)| {
                (
                    reason.as_str(),
                    format!("{route_pool_entry_id}:{display_name}"),
                    "unavailable".to_string(),
                )
            },
        );
        let display_problem = route_display_problem.or_else(|| {
            route
                .display_allocation_id
                .as_ref()
                .and_then(|id| {
                    display_states
                        .get(id)
                        .map(|state| (id.clone(), state.clone()))
                })
                .and_then(|(id, state)| {
                    if matches!(state.as_str(), "ready" | "allocating")
                        || (state == "pending" && pending_acquisition_routes.contains(&route.id))
                    {
                        None
                    } else {
                        Some(("display_allocation_unavailable", id, state))
                    }
                })
                .or_else(|| {
                    route
                        .display_allocation_id
                        .as_ref()
                        .filter(|id| !display_states.contains_key(*id))
                        .map(|id| {
                            (
                                "display_allocation_missing",
                                id.clone(),
                                "missing".to_string(),
                            )
                        })
                })
        });
        let browser_problem = route
            .browser_id
            .as_ref()
            .and_then(|id| browser_health.get(id).map(|health| (id.clone(), *health)))
            .and_then(|(id, health)| {
                if health == BrowserHealth::Ready {
                    None
                } else {
                    Some((
                        "browser_not_ready",
                        id,
                        service_browser_health_name(health).to_string(),
                    ))
                }
            })
            .or_else(|| {
                route
                    .browser_id
                    .as_ref()
                    .filter(|id| !browser_health.contains_key(*id))
                    .map(|id| ("browser_missing", id.clone(), "missing".to_string()))
            });
        let Some((reason, entity_id, entity_state)) = display_problem.or(browser_problem) else {
            continue;
        };
        route.state = "orphaned".to_string();
        route.last_provider_event = Some(reason.to_string());
        route.readiness = Some(json!({
            "state": "orphaned",
            "component": if reason.starts_with("route_display") {
                "route_display"
            } else if reason.starts_with("display") {
                "display_allocation"
            } else {
                "browser_process"
            },
            "reason": reason,
            "entityId": entity_id,
            "entityState": entity_state,
            "updatedAt": now,
        }));
        repair.orphaned_routes += 1;
    }

    let route_states = state
        .remote_view_routes
        .iter()
        .map(|(id, route)| (id.clone(), route.state.clone()))
        .collect::<BTreeMap<_, _>>();
    let route_browser_owners = state
        .remote_view_routes
        .iter()
        .map(|(id, route)| (id.clone(), route.browser_id.clone()))
        .collect::<BTreeMap<_, _>>();

    for entry in state.route_pool.values_mut() {
        if entry.state == "unavailable" {
            continue;
        }
        let Some(route_id) = entry.current_route_allocation_id.clone() else {
            continue;
        };
        let route_state = route_states.get(&route_id).map(String::as_str);
        if !matches!(route_state, Some("orphaned" | "released" | "failed")) {
            continue;
        }
        entry.state = "available".to_string();
        entry.current_route_allocation_id = None;
        entry.readiness = Some(json!({
            "state": "ready",
            "component": "route_ownership",
            "reason": "orphaned_route_released",
            "routePoolEntryId": entry.id,
            "releasedRouteId": route_id,
            "releasedRouteState": route_state,
            "updatedAt": now,
        }));
        repair.released_route_pool_entries += 1;
    }

    for lease in state.viewer_leases.values_mut() {
        if !viewer_lease_is_reconcile_active(lease) {
            continue;
        }
        let route_unavailable = lease.route_id.as_ref().is_none_or(|id| {
            let route_browser_id = route_browser_owners
                .get(id)
                .and_then(|browser_id| browser_id.as_deref());
            let route_available = matches!(
                route_states.get(id).map(String::as_str),
                Some("ready" | "reconnecting" | "allocating")
            ) || (route_states.get(id).map(String::as_str)
                == Some("pending")
                && pending_acquisition_routes.contains(id));
            !route_available
                || route_browser_id.is_none()
                || route_browser_id.is_some_and(|browser_id| {
                    browser_health.get(browser_id) != Some(&BrowserHealth::Ready)
                        || lease
                            .browser_id
                            .as_deref()
                            .is_some_and(|lease_browser_id| lease_browser_id != browser_id)
                })
        });
        if viewer_lease_is_expired(lease, &now) {
            lease.state = "expired".to_string();
            lease.last_viewer_event = Some("expired".to_string());
            lease.updated_at = Some(now.clone());
            lease.last_heartbeat_at = Some(now.clone());
            repair.expired_viewer_leases += 1;
        } else if route_unavailable
            && !boot_scope.requires_boot_verification(lease.boot_epoch.as_deref())
        {
            lease.state = "disconnected".to_string();
            lease.last_viewer_event = Some("route_unavailable".to_string());
            lease.updated_at = Some(now.clone());
            lease.last_heartbeat_at = Some(now.clone());
            repair.released_viewer_leases += 1;
        }
    }

    let active_viewer_leases = state
        .viewer_leases
        .iter()
        .filter(|(_id, lease)| viewer_lease_is_reconcile_active(lease))
        .map(|(id, _lease)| id.clone())
        .collect::<BTreeSet<_>>();
    let controller_routes_to_clear = state
        .remote_view_routes
        .iter()
        .filter(|(_route_id, route)| {
            route
                .controller_lease_id
                .as_ref()
                .is_some_and(|id| !active_viewer_leases.contains(id))
        })
        .map(|(route_id, _route)| route_id.clone())
        .collect::<Vec<_>>();
    let _controller_mutations = if controller_fence_held {
        Vec::new()
    } else {
        controller_routes_to_clear
            .iter()
            .map(|route_id| begin_service_controller_mutation(state, route_id))
            .collect::<Result<Vec<_>, _>>()
            .expect("desktop control effect fence must remain available")
    };
    for route_id in &controller_routes_to_clear {
        advance_route_controller_authority(state, route_id, None)
            .expect("route was resolved before controller reconciliation");
        repair.cleared_controller_leases += 1;
    }
    for route in state.remote_view_routes.values_mut() {
        route
            .viewer_lease_ids
            .retain(|id| active_viewer_leases.contains(id));
    }

    for browser in state.browsers.values_mut() {
        for stream in &mut browser.view_streams {
            stream
                .viewer_lease_ids
                .retain(|id| active_viewer_leases.contains(id));
            if let Some(route_id) = stream.route_id.as_ref() {
                if let Some(route) = state.remote_view_routes.get(route_id) {
                    stream.project_controller(route);
                    if let Some(mut readiness) = route.readiness.clone() {
                        let retained_display_content = stream
                            .remote_readiness
                            .as_ref()
                            .and_then(|value| value.get("displayContent").cloned())
                            .or_else(|| {
                                stream
                                    .readiness
                                    .as_ref()
                                    .and_then(|value| value.get("displayContent").cloned())
                            });
                        if readiness.get("displayContent").is_none() {
                            if let Some(display_content) = retained_display_content {
                                readiness["displayContent"] = display_content;
                            }
                        }
                        stream.remote_readiness = Some(readiness);
                    }
                }
            }
        }
    }
    reconcile_presentation_capacity_bindings(state);
    refresh_remote_view_attachability(state);

    repair
}

fn viewer_lease_is_reconcile_active(lease: &super::service_model::ViewerLease) -> bool {
    !matches!(
        lease.state.as_str(),
        "disconnected" | "expired" | "failed" | "released"
    )
}

fn viewer_lease_is_expired(lease: &super::service_model::ViewerLease, now: &str) -> bool {
    lease
        .expires_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_some_and(|expires_at| expires_at <= now)
}

fn reconcile_browser_targets(
    state: &mut ServiceState,
    browser_id: &str,
    browser: &BrowserProcess,
    targets: Vec<CdpHttpTargetInfo>,
) {
    let mut live_tab_ids = BTreeSet::new();
    let owner_session_id = browser.active_session_ids.first().cloned();

    for target in targets.into_iter().filter(should_track_service_target) {
        let tab_id = format!("target:{}", target.id);
        live_tab_ids.insert(tab_id.clone());
        state.tabs.insert(
            tab_id.clone(),
            BrowserTab {
                id: tab_id.clone(),
                browser_id: browser_id.to_string(),
                target_id: Some(target.id),
                lifecycle: TabLifecycle::Ready,
                url: empty_to_none(target.url),
                title: empty_to_none(target.title),
                owner_session_id: owner_session_id.clone(),
                ..state.tabs.get(&tab_id).cloned().unwrap_or_default()
            },
        );
    }

    for tab in state.tabs.values_mut() {
        if tab.browser_id == browser_id && !live_tab_ids.contains(&tab.id) {
            tab.lifecycle = TabLifecycle::Closed;
        }
    }

    if let Some(repair) = refresh_session_tab_relationships_for_browser(
        state,
        browser_id,
        owner_session_id.clone(),
        &live_tab_ids,
    ) {
        record_session_tab_ownership_repaired_event(state, browser_id, browser, repair);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionTabOwnershipRepair {
    owner_session_id: Option<String>,
    live_tab_ids: Vec<String>,
    removed_relations: Vec<SessionTabOwnershipRepairRelation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionTabOwnershipRepairRelation {
    session_id: String,
    tab_id: String,
}

fn refresh_session_tab_relationships_for_browser(
    state: &mut ServiceState,
    browser_id: &str,
    owner_session_id: Option<String>,
    live_tab_ids: &BTreeSet<String>,
) -> Option<SessionTabOwnershipRepair> {
    let browser_tab_ids = state
        .tabs
        .iter()
        .filter_map(|(tab_id, tab)| {
            if tab.browser_id == browser_id {
                Some(tab_id.clone())
            } else {
                None
            }
        })
        .collect::<BTreeSet<_>>();

    let mut removed_relations = Vec::new();
    for (session_id, session) in state.sessions.iter_mut() {
        session.tab_ids.retain(|tab_id| {
            if !browser_tab_ids.contains(tab_id) {
                return true;
            }
            let is_current_owner_live_tab = owner_session_id.as_deref()
                == Some(session_id.as_str())
                && live_tab_ids.contains(tab_id);
            if !is_current_owner_live_tab {
                removed_relations.push(SessionTabOwnershipRepairRelation {
                    session_id: session_id.clone(),
                    tab_id: tab_id.clone(),
                });
            }
            false
        });
    }

    if let Some(owner_session_id) = owner_session_id.clone() {
        let session = state
            .sessions
            .entry(owner_session_id.clone())
            .or_insert_with(|| BrowserSession {
                id: owner_session_id.clone(),
                ..BrowserSession::default()
            });
        merge_unique(&mut session.browser_ids, browser_id.to_string());
        for tab_id in live_tab_ids {
            merge_unique(&mut session.tab_ids, tab_id.clone());
        }
    }

    (!removed_relations.is_empty()).then(|| SessionTabOwnershipRepair {
        owner_session_id,
        live_tab_ids: live_tab_ids.iter().cloned().collect(),
        removed_relations,
    })
}

fn record_session_tab_ownership_repaired_event(
    state: &mut ServiceState,
    browser_id: &str,
    browser: &BrowserProcess,
    repair: SessionTabOwnershipRepair,
) {
    let removed_relations = repair
        .removed_relations
        .iter()
        .map(|relation| {
            serde_json::json!({
                "sessionId": relation.session_id,
                "tabId": relation.tab_id,
            })
        })
        .collect::<Vec<_>>();
    let mut event = ServiceEvent {
        kind: ServiceEventKind::Reconciliation,
        message: format!(
            "Repaired {} stale session tab ownership relationships for browser {}",
            repair.removed_relations.len(),
            browser_id
        ),
        browser_id: Some(browser_id.to_string()),
        details: Some(serde_json::json!({
            "action": "session_tab_ownership_repaired",
            "browserId": browser_id,
            "ownerSessionId": repair.owner_session_id,
            "liveTabIds": repair.live_tab_ids,
            "removedRelationshipCount": repair.removed_relations.len(),
            "removedRelations": removed_relations,
        })),
        ..new_service_event()
    };
    enrich_service_event_with_browser_context(&mut event, state, browser_id, browser);
    push_service_event(state, event);
}

fn close_browser_tabs(state: &mut ServiceState, browser_id: &str) {
    let closed_tab_ids = state
        .tabs
        .values_mut()
        .filter_map(|tab| {
            if tab.browser_id == browser_id && tab.lifecycle != TabLifecycle::Closed {
                tab.lifecycle = TabLifecycle::Closed;
                Some(tab.id.clone())
            } else {
                None
            }
        })
        .collect::<BTreeSet<_>>();

    if closed_tab_ids.is_empty() {
        return;
    }

    for session in state.sessions.values_mut() {
        session
            .tab_ids
            .retain(|tab_id| !closed_tab_ids.contains(tab_id));
    }
}

async fn fetch_cdp_targets(endpoint: &str) -> Result<Vec<CdpHttpTargetInfo>, String> {
    let Some(url) = cdp_list_url(endpoint) else {
        return Err("Invalid CDP endpoint".to_string());
    };
    let client = reqwest::Client::builder()
        .timeout(CDP_PROBE_TIMEOUT)
        .build()
        .map_err(|err| format!("Failed to build CDP target client: {}", err))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| format!("Failed to fetch CDP targets: {}", err))?;
    if !response.status().is_success() {
        return Err(format!("CDP target list returned {}", response.status()));
    }
    response
        .json::<Vec<CdpHttpTargetInfo>>()
        .await
        .map_err(|err| format!("Failed to parse CDP targets: {}", err))
}

async fn cdp_endpoint_reachable(endpoint: &str) -> bool {
    let Some(url) = cdp_version_url(endpoint) else {
        return false;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(CDP_PROBE_TIMEOUT)
        .build()
    else {
        return false;
    };
    let Ok(response) = client.get(url).send().await else {
        return false;
    };
    response.status().is_success()
}

fn cdp_list_url(endpoint: &str) -> Option<String> {
    let mut url = cdp_root_url(endpoint)?;
    url.set_path("/json/list");
    Some(url.to_string())
}

fn cdp_version_url(endpoint: &str) -> Option<String> {
    let mut url = cdp_root_url(endpoint)?;
    url.set_path("/json/version");
    Some(url.to_string())
}

fn cdp_root_url(endpoint: &str) -> Option<url::Url> {
    let mut url = url::Url::parse(endpoint).ok()?;
    match url.scheme() {
        "ws" => url.set_scheme("http").ok()?,
        "wss" => url.set_scheme("https").ok()?,
        "http" | "https" => {}
        _ => return None,
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

fn current_timestamp() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn new_service_event() -> ServiceEvent {
    let timestamp = current_timestamp();
    ServiceEvent {
        id: format!("event-{}", uuid::Uuid::new_v4()),
        timestamp,
        ..ServiceEvent::default()
    }
}

fn push_service_event(state: &mut ServiceState, event: ServiceEvent) {
    state.events.push(event);
    if state.events.len() > MAX_SERVICE_EVENTS {
        let excess = state.events.len() - MAX_SERVICE_EVENTS;
        state.events.drain(0..excess);
    }
}

fn service_browser_health_name(health: BrowserHealth) -> &'static str {
    match health {
        BrowserHealth::NotStarted => "not_started",
        BrowserHealth::Launching => "launching",
        BrowserHealth::Ready => "ready",
        BrowserHealth::Degraded => "degraded",
        BrowserHealth::ProcessExited => "process_exited",
        BrowserHealth::CdpDisconnected => "cdp_disconnected",
        BrowserHealth::Unreachable => "unreachable",
        BrowserHealth::Closing => "closing",
        BrowserHealth::Faulted => "faulted",
        BrowserHealth::Reconnecting => "reconnecting",
    }
}

#[allow(clippy::too_many_arguments)]
fn service_browser_recovery_override_event(
    browser: &BrowserProcess,
    previous_health: BrowserHealth,
    timestamp: &str,
    actor: &str,
    note: Option<&str>,
    service_name: Option<&str>,
    agent_name: Option<&str>,
    task_name: Option<&str>,
) -> ServiceEvent {
    let mut details = serde_json::json!({
        "incidentId": browser.id,
        "actor": actor,
        "action": "retry_enabled",
        "previousHealth": service_browser_health_name(previous_health),
        "currentHealth": service_browser_health_name(browser.health),
    });
    if let Some(note) = note {
        details["note"] = serde_json::json!(note);
    }
    ServiceEvent {
        id: format!("event-{}", uuid::Uuid::new_v4()),
        timestamp: timestamp.to_string(),
        kind: ServiceEventKind::BrowserRecoveryOverride,
        message: format!("Browser {} recovery retry enabled by {}", browser.id, actor),
        browser_id: Some(browser.id.clone()),
        profile_id: browser.profile_id.clone(),
        session_id: browser.active_session_ids.first().cloned(),
        service_name: service_name.map(str::to_string),
        agent_name: agent_name.map(str::to_string),
        task_name: task_name.map(str::to_string),
        provenance: None,
        terminal_outcome: None,
        previous_health: Some(previous_health),
        current_health: Some(browser.health),
        details: Some(details),
    }
}

pub fn record_browser_health_changed_event(
    state: &mut ServiceState,
    browser_id: &str,
    previous: Option<&BrowserProcess>,
    current: &BrowserProcess,
) {
    record_browser_health_changed_event_with_details(state, browser_id, previous, current, None);
}

pub fn record_browser_health_changed_event_with_details(
    state: &mut ServiceState,
    browser_id: &str,
    previous: Option<&BrowserProcess>,
    current: &BrowserProcess,
    extra_details: Option<serde_json::Value>,
) {
    let Some(previous) = previous else {
        return;
    };
    if previous.health == current.health && previous.last_error == current.last_error {
        return;
    }
    let mut details = serde_json::json!({
        "previousError": previous.last_error,
        "currentError": current.last_error,
    });
    if let Some(reason_kind) = recovery_reason_kind_value_for_health(current.health) {
        details["currentReasonKind"] = reason_kind;
    }
    if let Some(failure_class) = failure_class_for_health(current.health) {
        details["failureClass"] = serde_json::json!(failure_class);
    }
    if let Some(cause) = process_exit_cause_for_health(current.health) {
        details["processExitCause"] = serde_json::json!(cause.as_str());
    }
    if let Some(reason_kind) = recovery_reason_kind_value_for_health(previous.health) {
        details["previousReasonKind"] = reason_kind;
    }
    if let Some(serde_json::Value::Object(extra)) = extra_details {
        if let Some(details) = details.as_object_mut() {
            for (key, value) in extra {
                details.insert(key, value);
            }
        }
    }
    let mut event = ServiceEvent {
        kind: ServiceEventKind::BrowserHealthChanged,
        message: format!(
            "Browser {} health changed from {:?} to {:?}",
            browser_id, previous.health, current.health
        ),
        browser_id: Some(browser_id.to_string()),
        previous_health: Some(previous.health),
        current_health: Some(current.health),
        details: Some(details),
        ..new_service_event()
    };
    enrich_service_event_with_browser_context(&mut event, state, browser_id, current);
    push_service_event(state, event);
}

pub fn record_browser_launch_recorded_event(
    state: &mut ServiceState,
    browser_id: &str,
    previous: Option<&BrowserProcess>,
    current: &BrowserProcess,
    metadata: Option<&ServiceLaunchMetadata>,
) {
    let profile_selection_reason = current
        .active_session_ids
        .first()
        .and_then(|session_id| state.sessions.get(session_id))
        .and_then(|session| session.profile_selection_reason);
    let profile_lease_disposition = current
        .active_session_ids
        .first()
        .and_then(|session_id| state.sessions.get(session_id))
        .and_then(|session| session.profile_lease_disposition);
    let profile_lease_conflict_session_ids = current
        .active_session_ids
        .first()
        .and_then(|session_id| state.sessions.get(session_id))
        .map(|session| session.profile_lease_conflict_session_ids.clone())
        .unwrap_or_default();
    let mut details = serde_json::json!({
        "previousProfileId": previous.and_then(|browser| browser.profile_id.clone()),
        "currentProfileId": current.profile_id,
        "previousSessionIds": previous
            .map(|browser| browser.active_session_ids.clone())
            .unwrap_or_default(),
        "currentSessionIds": current.active_session_ids,
        "host": current.host,
        "pid": current.pid,
        "cdpEndpoint": current.cdp_endpoint,
        "profileSelectionReason": profile_selection_reason,
        "profileLeaseDisposition": profile_lease_disposition,
        "profileLeaseConflictSessionIds": profile_lease_conflict_session_ids,
    });
    if let Some(path) = metadata.and_then(|metadata| metadata.browser_stderr_log_path.as_deref()) {
        details["browserStderrLogPath"] = serde_json::json!(path);
    }
    if let Some(browser_capability_launch) =
        metadata.and_then(|metadata| metadata.browser_capability_launch.clone())
    {
        details["browserCapabilityLaunch"] = browser_capability_launch;
    }
    let mut event = ServiceEvent {
        kind: ServiceEventKind::BrowserLaunchRecorded,
        message: format!("Browser {} launch metadata recorded", browser_id),
        browser_id: Some(browser_id.to_string()),
        current_health: Some(current.health),
        details: Some(details),
        ..new_service_event()
    };
    enrich_service_event_with_browser_context(&mut event, state, browser_id, current);
    push_service_event(state, event);
}

pub fn record_browser_recovery_started_event(
    state: &mut ServiceState,
    browser_id: &str,
    current: &BrowserProcess,
    reason_kind: BrowserRecoveryReasonKind,
    reason: &str,
    policy: Option<BrowserRecoveryPolicy>,
) {
    record_browser_recovery_started_event_with_details(
        state,
        browser_id,
        current,
        reason_kind,
        reason,
        policy,
        None,
    );
}

pub fn record_browser_recovery_started_event_with_details(
    state: &mut ServiceState,
    browser_id: &str,
    current: &BrowserProcess,
    reason_kind: BrowserRecoveryReasonKind,
    reason: &str,
    policy: Option<BrowserRecoveryPolicy>,
    extra_details: Option<serde_json::Value>,
) {
    let mut details = serde_json::json!({
        "reasonKind": reason_kind.as_str(),
        "reason": reason,
        "pid": current.pid,
        "cdpEndpoint": current.cdp_endpoint,
    });
    if let Some(cause) = process_exit_cause_for_recovery_reason(reason_kind) {
        details["processExitCause"] = serde_json::json!(cause.as_str());
    }
    if let Some(failure_class) = failure_class_for_recovery_reason(reason_kind) {
        details["failureClass"] = serde_json::json!(failure_class);
    }
    if let Some(policy) = policy {
        details["attempt"] = serde_json::json!(policy.attempt);
        details["retryBudget"] = serde_json::json!(policy.retry_budget);
        details["retryBudgetExceeded"] = serde_json::json!(policy.retry_budget_exceeded);
        details["nextRetryDelayMs"] = serde_json::json!(policy.next_retry_delay_ms);
        details["policySource"] = serde_json::json!({
            "retryBudget": policy.source.retry_budget.as_str(),
            "baseBackoffMs": policy.source.base_backoff_ms.as_str(),
            "maxBackoffMs": policy.source.max_backoff_ms.as_str(),
        });
    }
    if let Some(serde_json::Value::Object(extra)) = extra_details {
        if let Some(details) = details.as_object_mut() {
            for (key, value) in extra {
                details.insert(key, value);
            }
        }
    }

    let mut event = ServiceEvent {
        kind: ServiceEventKind::BrowserRecoveryStarted,
        message: format!("Browser {} recovery started", browser_id),
        browser_id: Some(browser_id.to_string()),
        current_health: Some(current.health),
        details: Some(details),
        ..new_service_event()
    };
    enrich_service_event_with_browser_context(&mut event, state, browser_id, current);
    push_service_event(state, event);
}

fn enrich_service_event_with_browser_context(
    event: &mut ServiceEvent,
    state: &ServiceState,
    browser_id: &str,
    browser: &BrowserProcess,
) {
    let session_id = browser
        .active_session_ids
        .first()
        .cloned()
        .or_else(|| session_id_for_browser(state, browser_id));
    let session = session_id
        .as_ref()
        .and_then(|session_id| state.sessions.get(session_id));

    event.profile_id = browser
        .profile_id
        .clone()
        .or_else(|| session.and_then(|session| session.profile_id.clone()));
    event.session_id = session_id;
    event.service_name = session.and_then(|session| session.service_name.clone());
    event.agent_name = session.and_then(|session| session.agent_name.clone());
    event.task_name = session.and_then(|session| session.task_name.clone());
}

fn session_id_for_browser(state: &ServiceState, browser_id: &str) -> Option<String> {
    state.sessions.iter().find_map(|(session_id, session)| {
        session
            .browser_ids
            .iter()
            .any(|id| id == browser_id)
            .then(|| session_id.clone())
    })
}

fn record_health_transition_events(state: &mut ServiceState, before: &ServiceState) {
    let transitions: Vec<(String, BrowserProcess, BrowserProcess)> = state
        .browsers
        .iter()
        .filter_map(|(id, browser)| {
            before
                .browsers
                .get(id)
                .map(|previous| (id.clone(), previous.clone(), browser.clone()))
        })
        .collect();

    for (id, previous, current) in transitions {
        record_browser_health_changed_event(state, &id, Some(&previous), &current);
    }
}

fn record_tab_lifecycle_events(state: &mut ServiceState, before: &ServiceState) {
    let mut events = Vec::new();
    for (id, tab) in &state.tabs {
        let previous = before.tabs.get(id);
        if previous.is_some_and(|previous| previous == tab) {
            continue;
        }

        let message = match previous {
            None => format!("Tab {} opened", id),
            Some(previous) if previous.lifecycle != tab.lifecycle => format!(
                "Tab {} lifecycle changed from {:?} to {:?}",
                id, previous.lifecycle, tab.lifecycle
            ),
            Some(_) => format!("Tab {} metadata changed", id),
        };

        events.push(ServiceEvent {
            kind: ServiceEventKind::TabLifecycleChanged,
            message,
            browser_id: Some(tab.browser_id.clone()),
            details: Some(serde_json::json!({
                "tabId": id,
                "targetId": tab.target_id.clone(),
                "previousLifecycle": previous.map(|tab| tab.lifecycle),
                "currentLifecycle": tab.lifecycle,
                "previousUrl": previous.and_then(|tab| tab.url.clone()),
                "currentUrl": tab.url.clone(),
                "previousTitle": previous.and_then(|tab| tab.title.clone()),
                "currentTitle": tab.title.clone(),
                "ownerSessionId": tab.owner_session_id.clone(),
                "serviceTabHandle": tab.service_tab_handle.clone(),
            })),
            ..new_service_event()
        });
    }
    for event in events {
        push_service_event(state, event);
    }
}

fn changed_tab_count(state: &ServiceState, before: &ServiceState) -> usize {
    state
        .tabs
        .iter()
        .filter(|(id, tab)| before.tabs.get(*id) != Some(*tab))
        .count()
}

fn changed_browser_count(state: &ServiceState, before: &ServiceState) -> usize {
    let changed_or_new = state
        .browsers
        .iter()
        .filter(|(id, browser)| {
            before
                .browsers
                .get(*id)
                .map(|previous| {
                    previous.health != browser.health || previous.last_error != browser.last_error
                })
                .unwrap_or(true)
        })
        .count();
    let removed = before
        .browsers
        .keys()
        .filter(|id| !state.browsers.contains_key(*id))
        .count();
    changed_or_new + removed
}

fn remove_post_termination_browser_history(
    state: &mut ServiceState,
    boot_scope: &BootScope,
) -> usize {
    let browser_ids = state
        .browsers
        .iter()
        .filter(|(id, browser)| {
            !boot_scope.requires_boot_verification(browser.boot_epoch.as_deref())
                && historical_browser_placeholder(state, id, browser)
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    browser_ids
        .iter()
        .map(|id| {
            if let Some(browser) = state
                .browsers
                .get(id)
                .filter(|browser| browser.health == BrowserHealth::Degraded)
            {
                let details = serde_json::json!({
                    "action": "terminal_degraded_placeholder_removed",
                    "lastError": browser.last_error,
                    "lastHealthObservation": browser.last_health_observation,
                    "terminalEvidencePreserved": true,
                });
                push_service_event(
                    state,
                    ServiceEvent {
                        kind: ServiceEventKind::Reconciliation,
                        browser_id: Some(id.clone()),
                        message:
                            "Removed historical close failure after exact terminal cleanup proof"
                                .to_string(),
                        details: Some(details),
                        ..new_service_event()
                    },
                );
            }
            remove_browser_operational_record(state, id, None)
        })
        .sum()
}

/// Retire legacy late-close placeholders only when exact terminal ownership
/// agrees and no operational identity, session, tab, or presentation survives.
/// A degraded health label alone never proves process cleanup.
fn proven_terminal_degraded_placeholder(
    state: &ServiceState,
    browser_id: &str,
    browser: &BrowserProcess,
) -> bool {
    use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};
    if browser.profile_id.is_some()
        || browser.pid.is_some()
        || browser.cdp_endpoint.is_some()
        || browser.display_allocation_id.is_some()
        || !browser.view_streams.is_empty()
        || !browser.tab_handles.is_empty()
        || state.browser_process_identities.contains_key(browser_id)
        || state.tabs.values().any(|tab| tab.browser_id == browser_id)
    {
        return false;
    }
    let Some(lifecycle) = state
        .runtime_owner_registry
        .lifecycle_records()
        .get(browser_id)
    else {
        return false;
    };
    let Some(owner) = state
        .runtime_owner_registry
        .owner(&lifecycle.profile_identity_digest)
    else {
        return false;
    };
    lifecycle.logical_browser_id == browser_id
        && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Terminal
        && lifecycle.cleanup_obligation_state == CleanupObligationState::Satisfied
        && lifecycle
            .terminal_evidence
            .iter()
            .any(|evidence| evidence == "exact_process_exited")
        && lifecycle
            .terminal_evidence
            .iter()
            .any(|evidence| evidence == "profile_lock_released")
        && owner.browser_id == browser_id
        && owner.owner_generation == lifecycle.owner_generation
        && owner.pending_transfer.is_none()
        && !state
            .runtime_owner_registry
            .principal_bindings()
            .contains_key(&lifecycle.profile_identity_digest)
        && !state.sessions.contains_key(&owner.daemon_session_route)
        && !state
            .sessions
            .values()
            .any(|session| session.browser_ids.iter().any(|id| id == browser_id))
        && browser
            .active_session_ids
            .iter()
            .all(|session_id| session_id == &owner.daemon_session_route)
        && !state.browsers.iter().any(|(id, other)| {
            id != browser_id
                && other
                    .active_session_ids
                    .contains(&owner.daemon_session_route)
        })
}

/// Downgrade legacy `ready` rows after their last lease has been released.
/// A browser with no process, CDP endpoint, live tab, active session, or ready
/// view stream has no remaining runtime evidence and is only retained history.
fn normalize_ready_browsers_without_runtime_evidence(
    state: &mut ServiceState,
    boot_scope: &BootScope,
) {
    let browser_ids = state
        .browsers
        .iter()
        .filter(|(browser_id, browser)| {
            !boot_scope.requires_boot_verification(browser.boot_epoch.as_deref())
                && browser.health == BrowserHealth::Ready
                && browser.pid.is_none()
                && browser.cdp_endpoint.is_none()
                && browser.active_session_ids.iter().all(|session_id| {
                    state.sessions.get(session_id).is_none_or(|session| {
                        matches!(session.lease, LeaseState::Released | LeaseState::Expired)
                    })
                })
                && !state.tabs.values().any(|tab| {
                    tab.browser_id.as_str() == browser_id.as_str()
                        && tab.lifecycle != TabLifecycle::Closed
                })
                && !browser.view_streams.iter().any(|stream| {
                    stream
                        .readiness
                        .as_ref()
                        .and_then(|readiness| readiness.get("state"))
                        .and_then(|state| state.as_str())
                        == Some("ready")
                })
        })
        .map(|(browser_id, _)| browser_id.clone())
        .collect::<Vec<_>>();

    for browser_id in browser_ids {
        if let Some(browser) = state.browsers.get_mut(&browser_id) {
            browser.health = BrowserHealth::NotStarted;
            browser.last_error = None;
            browser.last_health_observation = None;
        }
    }
}

fn historical_browser_placeholder(
    state: &ServiceState,
    browser_id: &str,
    browser: &BrowserProcess,
) -> bool {
    if browser.health == BrowserHealth::Degraded {
        return proven_terminal_degraded_placeholder(state, browser_id, browser);
    }
    if !matches!(
        browser.health,
        BrowserHealth::NotStarted
            | BrowserHealth::ProcessExited
            | BrowserHealth::Faulted
            | BrowserHealth::Unreachable
    ) {
        return false;
    }
    if browser.pid.is_some() {
        return browser.health == BrowserHealth::ProcessExited;
    }
    if browser.cdp_endpoint.is_some() {
        return matches!(
            browser.health,
            BrowserHealth::ProcessExited | BrowserHealth::Unreachable
        );
    }
    !state
        .tabs
        .values()
        .any(|tab| tab.browser_id == browser_id && tab.lifecycle != TabLifecycle::Closed)
}

fn empty_to_none(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn merge_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

fn service_browser_id_for_session(session_id: &str) -> String {
    format!("session:{}", session_id)
}

fn should_track_service_target(target: &CdpHttpTargetInfo) -> bool {
    (target.target_type == "page" || target.target_type == "webview")
        && !target.url.starts_with("chrome://")
        && !target.url.starts_with("chrome-extension://")
        && !target.url.starts_with("devtools://")
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
struct CdpHttpTargetInfo {
    id: String,
    #[serde(rename = "type")]
    target_type: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::presentation_capacity::{
        PresentationCapacityAuthority, PresentationCapacityConfig, PresentationSlot,
        PresentationSlotState,
    };
    use crate::native::service_model::{
        ControlInputProvider, DisplayAllocation, JobState, RemoteViewAcquisitionLease,
        RemoteViewHandoff, RemoteViewRoute, RoutePoolEntry, ServiceJob, ServiceProvider,
        SitePolicy, ViewStream, ViewStreamProvider, ViewerLease,
    };
    use crate::native::service_store::{
        mutate_default_service_state, JsonServiceStateStore, ServiceStateStore,
    };
    use crate::test_utils::EnvGuard;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn reconciliation_retires_orphan_tab_records_without_erasing_history() {
        let mut state = ServiceState::default();
        state.tabs.insert(
            "orphan".into(),
            BrowserTab {
                id: "orphan".into(),
                browser_id: "missing-browser".into(),
                target_id: Some("old-target".into()),
                lifecycle: TabLifecycle::Ready,
                url: Some("https://synthetic.test/work".into()),
                ..Default::default()
            },
        );
        state.tabs.insert(
            "terminal".into(),
            BrowserTab {
                id: "terminal".into(),
                browser_id: "missing-browser".into(),
                lifecycle: TabLifecycle::Closed,
                ..Default::default()
            },
        );
        reconcile_service_state(&mut state).await;
        assert_eq!(state.tabs["orphan"].lifecycle, TabLifecycle::Closed);
        assert_eq!(
            state.tabs["orphan"].target_id.as_deref(),
            Some("old-target")
        );
        assert_eq!(
            state.tabs["orphan"].url.as_deref(),
            Some("https://synthetic.test/work")
        );
        assert_eq!(
            state.tabs.len(),
            2,
            "reconciliation preserves attributable history"
        );
        assert_eq!(state.tabs["terminal"].lifecycle, TabLifecycle::Closed);
        let first_tabs = state.tabs.clone();
        reconcile_service_state(&mut state).await;
        assert_eq!(
            state.tabs, first_tabs,
            "a repeated census does not change terminal records"
        );
    }

    #[tokio::test]
    async fn orphan_reconciliation_preserves_concurrently_registered_owner() {
        let mut before = ServiceState::default();
        before.tabs.insert(
            "tab".into(),
            BrowserTab {
                id: "tab".into(),
                browser_id: "late-owner".into(),
                target_id: Some("target".into()),
                lifecycle: TabLifecycle::Ready,
                ..Default::default()
            },
        );
        let mut observed = before.clone();
        reconcile_service_state(&mut observed).await;
        let mut current = before.clone();
        current.browsers.insert(
            "late-owner".into(),
            BrowserProcess {
                id: "late-owner".into(),
                health: BrowserHealth::Ready,
                ..Default::default()
            },
        );
        merge_reconciled_service_state(&mut current, &before, &observed);
        assert_eq!(
            current.tabs["tab"].lifecycle,
            TabLifecycle::Ready,
            "a newer owner registration invalidates the orphan observation"
        );
    }

    fn service_state_with_browser(browser: BrowserProcess) -> ServiceState {
        ServiceState {
            browsers: BTreeMap::from([(browser.id.clone(), browser)]),
            ..ServiceState::default()
        }
    }

    fn temp_home(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "agent-browser-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn closing_runtime_lifecycle_state(
        profile_root: &std::path::Path,
        process_group_id: u32,
    ) -> ServiceState {
        use crate::native::service_model::BrowserProfile;
        use crate::runtime_owner_transfer::{
            CleanupObligationState, ProfileOwner, ProfileOwnerState, RuntimeLaneLifecycleState,
            RuntimeLifecycleRecord, RuntimeOwnerRegistry,
        };

        let profile_identity_digest =
            agent_browser_lease_authority::canonical_profile_identity_digest(profile_root).unwrap();
        let logical_browser_id = "browser-closing".to_string();
        let owner_generation = 7;
        let owner = ProfileOwner {
            owner_id: "owner-closing".to_string(),
            profile_identity_digest: profile_identity_digest.clone(),
            state: ProfileOwnerState::Ready,
            owner_generation,
            browser_id: logical_browser_id.clone(),
            daemon_session_route: "session-closing".to_string(),
            process_instance_digest: "process-closing".to_string(),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "cdp-closing".to_string(),
            target_set_digest: "targets-closing".to_string(),
            pending_transfer: None,
            last_transition: None,
        };
        let mut runtime_owner_registry = RuntimeOwnerRegistry::from_owner(owner);
        crate::runtime_owner_transfer::edit_registry_fixture(&mut runtime_owner_registry)
            .lifecycle_rows
            .insert(
                logical_browser_id.clone(),
                RuntimeLifecycleRecord {
                    logical_browser_id,
                    boot_epoch: None,
                    profile_identity_digest,
                    owner_generation,
                    lifecycle_state: RuntimeLaneLifecycleState::Closing,
                    cleanup_obligation_state: CleanupObligationState::Owned,
                    process_group_id: Some(process_group_id),
                    package_launch_identity_digest: Some("package-closing".to_string()),
                    terminal_evidence: Vec::new(),
                },
            );

        ServiceState {
            profiles: BTreeMap::from([(
                "profile-closing".to_string(),
                BrowserProfile {
                    id: "profile-closing".to_string(),
                    name: "Closing profile".to_string(),
                    user_data_dir: Some(profile_root.to_string_lossy().into_owned()),
                    persistent: true,
                    ..BrowserProfile::default()
                },
            )]),
            runtime_owner_registry,
            ..ServiceState::default()
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_completes_exact_closing_lane_when_process_and_lock_are_absent() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let profile_root = temp_home("service-health-absent-closing-lifecycle");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_000_000..2_001_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                "service_reconcile_profile_lock_absent".to_string(),
            ]
        );
        assert_eq!(
            state
                .events
                .last()
                .and_then(|event| event.details.as_ref())
                .and_then(|details| details.get("completedRuntimeLifecycles"))
                .and_then(Value::as_u64),
            Some(1)
        );
        let _ = fs::remove_dir_all(profile_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_completes_abandoned_ready_lane_only_without_live_projection() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let profile_root = temp_home("service-health-absent-ready-lifecycle");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_010_000..2_011_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .lifecycle_rows
            .get_mut("browser-closing")
            .unwrap()
            .lifecycle_state = RuntimeLaneLifecycleState::Ready;

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                "service_reconcile_profile_lock_absent".to_string(),
                "service_reconcile_browser_projection_absent".to_string(),
            ]
        );
        let _ = fs::remove_dir_all(profile_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_completes_abandoned_transfer_lane_only_without_live_projection() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let profile_root = temp_home("service-health-absent-transfer-lifecycle");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_020_000..2_021_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let lifecycle = registry_fixture
            .lifecycle_rows
            .get_mut("browser-closing")
            .unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Transferring;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Transferring;
        drop(registry_fixture);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                "service_reconcile_profile_lock_absent".to_string(),
                "service_reconcile_browser_projection_absent".to_string(),
                "service_reconcile_transfer_authority_absent".to_string(),
            ]
        );
        let _ = fs::remove_dir_all(profile_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_preserves_transfer_lane_with_pending_authority() {
        use crate::runtime_adoption::BrowserAdoptionMode;
        use crate::runtime_owner_transfer::{
            CleanupObligationState, OwnerTransferProposal, OwnerTransferRequest,
            RuntimeLaneLifecycleState,
        };

        let profile_root = temp_home("service-health-pending-transfer-lifecycle");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_030_000..2_031_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);
        let profile_identity_digest = state
            .runtime_owner_registry
            .owners()
            .keys()
            .next()
            .unwrap()
            .clone();
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let owner = registry_fixture
            .owner_records
            .get_mut(&profile_identity_digest)
            .unwrap();
        owner.pending_transfer = Some(OwnerTransferProposal {
            request: OwnerTransferRequest {
                mode: BrowserAdoptionMode::CooperativeTransfer,
                logical_browser_id: owner.browser_id.clone(),
                profile_identity_digest: profile_identity_digest.clone(),
                expected_owner_id: Some(owner.owner_id.clone()),
                expected_owner_generation: owner.owner_generation,
                candidate_owner_id: "candidate-owner".to_string(),
                candidate_daemon_session_route: "candidate-route".to_string(),
                process_instance_digest: owner.process_instance_digest.clone(),
                browser_family: owner.browser_family.clone(),
                cdp_endpoint_identity_digest: owner.cdp_endpoint_identity_digest.clone(),
                target_set_digest: owner.target_set_digest.clone(),
                selected_target_identity_digest: "selected-target".to_string(),
                transfer_nonce_digest: "transfer-nonce".to_string(),
            },
            previous_owner_generation: owner.owner_generation,
            candidate_owner_generation: owner.owner_generation + 1,
            candidate_effect_capable: false,
        });
        drop(registry_fixture);
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let lifecycle = registry_fixture
            .lifecycle_rows
            .get_mut("browser-closing")
            .unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Transferring;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Transferring;
        drop(registry_fixture);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Transferring
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Transferring
        );
        assert!(lifecycle.terminal_evidence.is_empty());
        let _ = fs::remove_dir_all(profile_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_resolves_managed_profile_shorthand_for_absent_closing_lane() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let profile_id = format!(
            "service-health-managed-shorthand-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let profile_root = crate::runtime_profile::runtime_profile_user_data_dir(&profile_id)
            .expect("managed runtime profile root");
        let absent_process_group = (2_001_000..2_002_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);
        let profile = state.profiles.values_mut().next().unwrap();
        profile.id = profile_id.clone();
        profile.user_data_dir = Some(profile_id);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                "service_reconcile_profile_lock_absent".to_string(),
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_completes_exact_closing_lane_with_stale_matching_lock_pid() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};
        use std::os::unix::fs::symlink;

        let profile_root = temp_home("service-health-stale-closing-lock");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_002_000..2_003_000)
            .find(|process_group_id| {
                !process_group_is_running(*process_group_id)
                    && !process_is_running(*process_group_id)
            })
            .unwrap();
        symlink(
            format!("fixture-host-{absent_process_group}"),
            profile_root.join("SingletonLock"),
        )
        .unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, absent_process_group);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                format!("service_reconcile_profile_lock_stale_pid_absent:{absent_process_group}"),
            ]
        );
        let _ = fs::remove_dir_all(profile_root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_preserves_closing_lane_while_recorded_process_group_is_live() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let profile_root = temp_home("service-health-live-closing-lifecycle");
        fs::create_dir_all(&profile_root).unwrap();
        let live_process_group = unsafe { libc::getpgrp() as u32 };
        let mut state = closing_runtime_lifecycle_state(&profile_root, live_process_group);

        reconcile_service_state(&mut state).await;

        let lifecycle = &state.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Closing
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Owned
        );
        assert!(lifecycle.terminal_evidence.is_empty());
        assert_eq!(
            state
                .events
                .last()
                .and_then(|event| event.details.as_ref())
                .and_then(|details| details.get("completedRuntimeLifecycles"))
                .and_then(Value::as_u64),
            Some(0)
        );
        let _ = fs::remove_dir_all(profile_root);
    }

    #[test]
    fn reconciliation_cannot_erase_newer_tab_custody_or_resurrect_removed_tabs() {
        use crate::native::service_profile_access_policy::ProfileChildAccess;
        let tab = BrowserTab {
            id: "target:owned".into(),
            browser_id: "browser".into(),
            target_id: Some("owned".into()),
            lifecycle: TabLifecycle::Ready,
            ..BrowserTab::default()
        };
        // A probe begins before the broker records its newly admitted child.
        for already_observed in [false, true] {
            let mut before = ServiceState::default();
            if already_observed {
                before.tabs.insert(tab.id.clone(), tab.clone());
            }
            let mut reconciled = before.clone();
            let mut observed = tab.clone();
            observed.title = Some("Observed title".into());
            reconciled.tabs.insert(tab.id.clone(), observed.clone());
            let mut current = before.clone();
            let mut owned = tab.clone();
            owned.profile_access = Some(ProfileChildAccess {
                subject_id: Some("original-client".into()),
                connection_instance_id: Some("original-connection".into()),
                ..ProfileChildAccess::default()
            });
            owned.work_lease_id = Some("current-work-lease".into());
            owned.work_lease_revision = 2;
            current.tabs.insert(tab.id.clone(), owned.clone());
            merge_reconciled_service_state(&mut current, &before, &reconciled);
            assert_eq!(current.tabs[&tab.id].profile_access, owned.profile_access);
            assert_eq!(current.tabs[&tab.id].work_lease_revision, 2);

            let mut unchanged = before.clone();
            merge_reconciled_service_state(&mut unchanged, &before, &reconciled);
            assert_eq!(unchanged.tabs[&tab.id].title, observed.title);

            if already_observed {
                let mut removed = before.clone();
                removed.tabs.remove(&tab.id);
                merge_reconciled_service_state(&mut removed, &before, &reconciled);
                assert!(!removed.tabs.contains_key(&tab.id));
            }
        }
    }

    #[test]
    fn merge_reconciled_service_state_preserves_newer_mutations() {
        let before = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    profile_id: Some("work-before".to_string()),
                    health: BrowserHealth::Ready,
                    active_session_ids: vec!["session-1".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "session-1".to_string(),
                BrowserSession {
                    id: "session-1".to_string(),
                    service_name: Some("JournalDownloader".to_string()),
                    browser_ids: vec!["browser-1".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            events: vec![ServiceEvent {
                id: "event-before".to_string(),
                kind: ServiceEventKind::Reconciliation,
                message: "before".to_string(),
                ..ServiceEvent::default()
            }],
            ..ServiceState::default()
        };
        let mut reconciled = before.clone();
        reconciled.control_plane = Some(crate::native::service_model::ControlPlaneSnapshot {
            worker_state: "ready".to_string(),
            queue_capacity: 256,
            ..crate::native::service_model::ControlPlaneSnapshot::default()
        });
        reconciled.reconciliation = Some(ServiceReconciliationSnapshot {
            last_reconciled_at: Some("2026-04-22T00:00:01Z".to_string()),
            browser_count: 1,
            changed_browsers: 1,
            ..ServiceReconciliationSnapshot::default()
        });
        reconciled.browsers.insert(
            "browser-1".to_string(),
            BrowserProcess {
                id: "browser-1".to_string(),
                profile_id: Some("work-before".to_string()),
                health: BrowserHealth::Unreachable,
                last_error: Some("CDP endpoint is unreachable".to_string()),
                active_session_ids: vec!["session-1".to_string()],
                ..BrowserProcess::default()
            },
        );
        reconciled.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                lifecycle: TabLifecycle::Ready,
                title: Some("Example".to_string()),
                owner_session_id: Some("session-1".to_string()),
                ..BrowserTab::default()
            },
        );
        reconciled.sessions.get_mut("session-1").unwrap().tab_ids =
            vec!["target:page-1".to_string()];
        reconciled.events.push(ServiceEvent {
            id: "event-reconcile".to_string(),
            kind: ServiceEventKind::BrowserHealthChanged,
            message: "health changed".to_string(),
            browser_id: Some("browser-1".to_string()),
            ..ServiceEvent::default()
        });

        let mut target = before.clone();
        target.browsers.get_mut("browser-1").unwrap().profile_id = Some("work-current".to_string());
        target.jobs.insert(
            "job-current".to_string(),
            ServiceJob {
                id: "job-current".to_string(),
                action: "navigate".to_string(),
                state: JobState::Queued,
                ..ServiceJob::default()
            },
        );
        target.site_policies.insert(
            "google".to_string(),
            SitePolicy {
                id: "google".to_string(),
                origin_pattern: "https://accounts.google.com".to_string(),
                ..SitePolicy::default()
            },
        );
        target.providers.insert(
            "manual".to_string(),
            ServiceProvider {
                id: "manual".to_string(),
                display_name: "Manual approval".to_string(),
                ..ServiceProvider::default()
            },
        );
        target.events.push(ServiceEvent {
            id: "event-current".to_string(),
            kind: ServiceEventKind::IncidentAcknowledged,
            message: "current".to_string(),
            ..ServiceEvent::default()
        });

        merge_reconciled_service_state(&mut target, &before, &reconciled);

        let browser = &target.browsers["browser-1"];
        assert_eq!(browser.profile_id.as_deref(), Some("work-current"));
        assert_eq!(browser.health, BrowserHealth::Unreachable);
        assert_eq!(
            browser.last_error.as_deref(),
            Some("CDP endpoint is unreachable")
        );
        assert!(target.jobs.contains_key("job-current"));
        assert!(target.site_policies.contains_key("google"));
        assert!(target.providers.contains_key("manual"));
        assert!(target
            .events
            .iter()
            .any(|event| event.id == "event-current"));
        assert!(target
            .events
            .iter()
            .any(|event| event.id == "event-reconcile"));
        assert_eq!(
            target.sessions["session-1"].service_name.as_deref(),
            Some("JournalDownloader")
        );
        assert_eq!(
            target.sessions["session-1"].tab_ids,
            vec!["target:page-1".to_string()]
        );
        assert_eq!(
            target.tabs["target:page-1"].title.as_deref(),
            Some("Example")
        );
        assert_eq!(
            target
                .control_plane
                .as_ref()
                .map(|snapshot| snapshot.queue_capacity),
            Some(256)
        );
        assert_eq!(
            target
                .reconciliation
                .as_ref()
                .map(|snapshot| snapshot.changed_browsers),
            Some(1)
        );
    }

    #[test]
    fn merge_reconciled_service_state_persists_expired_lease_without_overwriting_renewal() {
        let before = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    active_session_ids: vec!["session-1".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "session-1".to_string(),
                BrowserSession {
                    id: "session-1".to_string(),
                    lease: LeaseState::Exclusive,
                    browser_ids: vec!["browser-missing".to_string()],
                    last_lease_observed_at: Some("2026-07-25T00:00:00Z".to_string()),
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut reconciled = before.clone();
        let reconciled_session = reconciled.sessions.get_mut("session-1").unwrap();
        reconciled_session.lease = LeaseState::Expired;
        reconciled_session.last_lease_observed_at = Some("2026-07-25T00:01:00Z".to_string());

        let mut unchanged_target = before.clone();
        merge_reconciled_service_state(&mut unchanged_target, &before, &reconciled);
        assert_eq!(
            unchanged_target.sessions["session-1"].lease,
            LeaseState::Expired
        );
        assert_eq!(
            unchanged_target.sessions["session-1"]
                .last_lease_observed_at
                .as_deref(),
            Some("2026-07-25T00:01:00Z")
        );
        assert!(unchanged_target.browsers["browser-1"]
            .active_session_ids
            .is_empty());

        let mut renewed_target = before.clone();
        let renewed_session = renewed_target.sessions.get_mut("session-1").unwrap();
        renewed_session.lease = LeaseState::HumanTakeover;
        renewed_session.last_lease_observed_at = Some("2026-07-25T00:02:00Z".to_string());
        merge_reconciled_service_state(&mut renewed_target, &before, &reconciled);
        assert_eq!(
            renewed_target.sessions["session-1"].lease,
            LeaseState::HumanTakeover
        );
        assert_eq!(
            renewed_target.sessions["session-1"]
                .last_lease_observed_at
                .as_deref(),
            Some("2026-07-25T00:02:00Z")
        );
        assert_eq!(
            renewed_target.browsers["browser-1"].active_session_ids,
            vec!["session-1".to_string()]
        );
    }

    #[test]
    fn merge_reconciled_service_state_preserves_live_owner_daemon_route_after_lease_expiry() {
        let profile_root = temp_home("live-owner-expired-lease-profile");
        fs::create_dir_all(&profile_root).unwrap();
        let profile_digest =
            agent_browser_lease_authority::canonical_profile_identity_digest(&profile_root)
                .unwrap();
        let profile_id = "bill-soylei";
        let owner_route = "handoff-owner-route";
        let browser_id = "browser-1";
        let before = ServiceState {
            profiles: BTreeMap::from([(
                profile_id.to_string(),
                crate::native::service_model::BrowserProfile {
                    id: profile_id.to_string(),
                    user_data_dir: Some(profile_root.display().to_string()),
                    ..Default::default()
                },
            )]),
            browsers: BTreeMap::from([(
                browser_id.to_string(),
                BrowserProcess {
                    id: browser_id.to_string(),
                    profile_id: Some(profile_id.to_string()),
                    health: BrowserHealth::Ready,
                    pid: Some(49_619),
                    cdp_endpoint: Some("ws://127.0.0.1:37075/devtools/browser/fixture".to_string()),
                    active_session_ids: Vec::new(),
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                owner_route.to_string(),
                BrowserSession {
                    id: owner_route.to_string(),
                    profile_id: Some(profile_id.to_string()),
                    lease: LeaseState::Shared,
                    browser_ids: vec![browser_id.to_string()],
                    expires_at: Some("2026-01-01T00:00:00Z".to_string()),
                    ..BrowserSession::default()
                },
            )]),
            runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-1".to_string(),
                    profile_identity_digest: profile_digest,
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                    owner_generation: 62,
                    browser_id: browser_id.to_string(),
                    daemon_session_route: owner_route.to_string(),
                    process_instance_digest: "process-digest".to_string(),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "cdp-digest".to_string(),
                    target_set_digest: "target-digest".to_string(),
                    pending_transfer: None,
                    last_transition: None,
                },
            ),
            ..ServiceState::default()
        };
        let mut reconciled = before.clone();
        reconciled.sessions.get_mut(owner_route).unwrap().lease = LeaseState::Expired;

        let mut target = before.clone();
        merge_reconciled_service_state(&mut target, &before, &reconciled);

        assert_eq!(target.sessions[owner_route].lease, LeaseState::Expired);
        assert_eq!(
            target.browsers[browser_id].active_session_ids,
            vec![owner_route.to_string()]
        );
        let mut options = crate::LaunchOptions::default();
        let selection =
            crate::native::action_runtime::runtime::apply_existing_session_profile_selection(
                &mut options,
                &serde_json::json!({
                    "action": "tab_new",
                    "browserId": browser_id,
                    "sessionName": owner_route,
                }),
                Some(owner_route),
                &target,
            )
            .unwrap();
        assert_eq!(
            selection,
            Some(crate::native::service_model::ProfileSelectionReason::ExistingOwner)
        );
        assert_eq!(options.runtime_profile.as_deref(), Some(profile_id));
        fs::remove_dir_all(profile_root).unwrap();
    }

    #[test]
    fn merge_reconciled_service_state_preserves_completed_acquisition() {
        let before: ServiceState = serde_json::from_value(serde_json::json!({
            "displayAllocations": {"display": {
                "id": "display", "state": "pending", "routeIds": ["route"]
            }},
            "remoteViewRoutes": {"route": {
                "id": "route", "state": "pending", "displayAllocationId": "display"
            }},
            "routePool": {"pool": {
                "id": "pool", "routeId": "route", "state": "pending"
            }},
            "remoteViewAcquisitionLeases": {"acquisition": {
                "id": "acquisition", "browserId": "browser", "sessionId": "session",
                "routeId": "route", "displayAllocationId": "display",
                "routePoolEntryId": "pool", "state": "pending", "phase": "reserved"
            }}
        }))
        .unwrap();
        // A health probe starts while acquisition is pending. Checkout completes
        // before that probe writes its unchanged pending snapshot back.
        let reconciled = before.clone();
        let mut target = before.clone();
        super::super::remote_view_finalization::finalize_route_bound_acquisition(
            &mut target,
            "acquisition",
            &serde_json::json!({"routeBinding": {"launchDisplayName": ":14"}}),
            "2026-09-08T03:34:52Z",
        )
        .unwrap();
        let completed_display = target.display_allocations["display"].clone();
        let completed_route = target.remote_view_routes["route"].clone();
        let completed_pool = target.route_pool["pool"].clone();

        merge_reconciled_service_state(&mut target, &before, &reconciled);

        assert_eq!(
            target.remote_view_acquisition_leases["acquisition"].state,
            "completed"
        );
        assert_eq!(target.display_allocations["display"], completed_display);
        assert_eq!(target.remote_view_routes["route"], completed_route);
        assert_eq!(target.route_pool["pool"], completed_pool);

        // A later probe based on the completed state must still publish real
        // health changes; preserving checkout is not permanent immunity.
        let fresh_before = target.clone();
        let mut fresh_reconciled = fresh_before.clone();
        fresh_reconciled
            .display_allocations
            .get_mut("display")
            .unwrap()
            .state = "orphaned".into();
        fresh_reconciled
            .remote_view_routes
            .get_mut("route")
            .unwrap()
            .state = "orphaned".into();
        merge_reconciled_service_state(&mut target, &fresh_before, &fresh_reconciled);
        assert_eq!(target.display_allocations["display"].state, "orphaned");
        assert_eq!(target.remote_view_routes["route"].state, "orphaned");
    }

    #[test]
    fn merge_reconciled_service_state_preserves_newer_remote_view_release() {
        let allocation_id = "remote-view-display:13".to_string();
        let route_id = "guacamole:3".to_string();
        let pool_entry_id = "guacamole-rdp-a".to_string();
        let browser_id = "session:s12-cycle-03".to_string();
        let session_id = "s12-cycle-03".to_string();

        let before = ServiceState {
            display_allocations: BTreeMap::from([(
                allocation_id.clone(),
                DisplayAllocation {
                    id: allocation_id.clone(),
                    owner_browser_id: Some(browser_id.clone()),
                    owner_session_id: Some(session_id.clone()),
                    state: "ready".to_string(),
                    route_ids: vec![route_id.clone()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                route_id.clone(),
                RemoteViewRoute {
                    id: route_id.clone(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some(allocation_id.clone()),
                    browser_id: Some(browser_id.clone()),
                    session_id: Some(session_id.clone()),
                    state: "ready".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                pool_entry_id.clone(),
                RoutePoolEntry {
                    id: pool_entry_id.clone(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: route_id.clone(),
                    state: "checked_out".to_string(),
                    current_route_allocation_id: Some(route_id.clone()),
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };

        let mut reconciled = before.clone();
        reconciled
            .display_allocations
            .get_mut(&allocation_id)
            .unwrap()
            .state = "orphaned".to_string();
        reconciled
            .remote_view_routes
            .get_mut(&route_id)
            .unwrap()
            .state = "orphaned".to_string();

        let mut target = before.clone();
        let target_allocation = target.display_allocations.get_mut(&allocation_id).unwrap();
        target_allocation.state = "released".to_string();
        target_allocation.route_ids.clear();
        target_allocation.readiness = Some(serde_json::json!({
            "state": "released",
            "reason": "operator_requested_close",
        }));

        let target_route = target.remote_view_routes.get_mut(&route_id).unwrap();
        target_route.state = "released".to_string();
        target_route.last_provider_event = Some("route_released_after_browser_close".to_string());
        target_route.readiness = Some(serde_json::json!({
            "state": "released",
            "reason": "browser_closed",
        }));

        let target_pool_entry = target.route_pool.get_mut(&pool_entry_id).unwrap();
        target_pool_entry.state = "available".to_string();
        target_pool_entry.current_route_allocation_id = None;

        merge_reconciled_service_state(&mut target, &before, &reconciled);

        assert_eq!(target.display_allocations[&allocation_id].state, "released");
        assert!(target.display_allocations[&allocation_id]
            .route_ids
            .is_empty());
        assert_eq!(target.remote_view_routes[&route_id].state, "released");
        assert_eq!(
            target.remote_view_routes[&route_id]
                .last_provider_event
                .as_deref(),
            Some("route_released_after_browser_close")
        );
        assert_eq!(target.route_pool[&pool_entry_id].state, "available");
        assert_eq!(
            target.route_pool[&pool_entry_id].current_route_allocation_id,
            None
        );
    }

    #[test]
    fn merge_reconciled_service_state_preserves_newer_route_pool_checkout() {
        let entry_id = "guacamole-rdp-a".to_string();
        let before = ServiceState {
            route_pool: BTreeMap::from([(
                entry_id.clone(),
                RoutePoolEntry {
                    id: entry_id.clone(),
                    provider: ViewStreamProvider::RdpGateway,
                    route_id: "guacamole:4".to_string(),
                    state: "available".to_string(),
                    ..RoutePoolEntry::default()
                },
            )]),
            ..ServiceState::default()
        };

        let mut reconciled = before.clone();
        let reconciled_entry = reconciled.route_pool.get_mut(&entry_id).unwrap();
        reconciled_entry.route_id = "guacamole:1".to_string();
        reconciled_entry.state = "available".to_string();

        let mut target = before.clone();
        let target_entry = target.route_pool.get_mut(&entry_id).unwrap();
        target_entry.state = "checked_out".to_string();
        target_entry.current_route_allocation_id = Some("guacamole:4".to_string());

        merge_reconciled_service_state(&mut target, &before, &reconciled);

        let retained = &target.route_pool[&entry_id];
        assert_eq!(retained.route_id, "guacamole:4");
        assert_eq!(retained.state, "checked_out");
        assert_eq!(
            retained.current_route_allocation_id.as_deref(),
            Some("guacamole:4")
        );
    }

    #[test]
    fn merge_reconciled_service_state_removes_unchanged_terminated_records() {
        let before = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::Ready,
                    active_session_ids: vec!["session-1".to_string()],
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "session-1".to_string(),
                BrowserSession {
                    id: "session-1".to_string(),
                    browser_ids: vec!["browser-1".to_string()],
                    tab_ids: vec!["target:old".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            tabs: BTreeMap::from([(
                "target:old".to_string(),
                BrowserTab {
                    id: "target:old".to_string(),
                    browser_id: "browser-1".to_string(),
                    session_id: Some("session-1".to_string()),
                    lifecycle: TabLifecycle::Ready,
                    ..BrowserTab::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut target = before.clone();
        let mut reconciled = before.clone();
        remove_browser_operational_record(&mut reconciled, "browser-1", Some("session-1"));

        merge_reconciled_service_state(&mut target, &before, &reconciled);

        assert!(!target.browsers.contains_key("browser-1"));
        assert!(!target.sessions.contains_key("session-1"));
        assert!(!target.tabs.contains_key("target:old"));
    }

    #[test]
    fn reconcile_fences_only_primary_controller_authority_changes() {
        let before = ServiceState {
            remote_view_routes: BTreeMap::from([(
                "guacamole:3".to_string(),
                RemoteViewRoute {
                    id: "guacamole:3".to_string(),
                    controller_lease_id: Some("viewer:fixture-agent".to_string()),
                    controller_epoch: 7,
                    readiness: Some(json!({ "state": "ready" })),
                    ..RemoteViewRoute::default()
                },
            )]),
            ..ServiceState::default()
        };
        let mut health_only = before.clone();
        health_only
            .remote_view_routes
            .get_mut("guacamole:3")
            .unwrap()
            .readiness = Some(json!({
            "state": "ready",
            "observedAt": "2026-08-26T19:30:00Z",
        }));

        assert!(reconciled_controller_authority_changes(&before, &health_only).is_empty());

        let mut controller_released = health_only;
        let route = controller_released
            .remote_view_routes
            .get_mut("guacamole:3")
            .unwrap();
        route.controller_lease_id = None;
        route.controller_epoch += 1;
        assert_eq!(
            reconciled_controller_authority_changes(&before, &controller_released),
            vec!["guacamole:3".to_string()]
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn previous_boot_reconciliation_expires_attachment_without_using_recycled_pid() {
        let home = temp_home("service-health-previous-boot");
        let profile_root = home.join("profile");
        fs::create_dir_all(&profile_root).unwrap();
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        let previous_boot = "linux:previous-fixture-boot";
        let host = crate::process_identity::current_boot_host_id().unwrap();
        let mut state = ServiceState::default();
        state.boot_hosts.insert(previous_boot.into(), host);
        state.profiles.insert(
            "profile".into(),
            crate::native::service_model::BrowserProfile {
                id: "profile".into(),
                user_data_dir: Some(profile_root.to_string_lossy().into_owned()),
                persistent: true,
                ..Default::default()
            },
        );
        state.browsers.insert(
            "browser".into(),
            BrowserProcess {
                id: "browser".into(),
                boot_epoch: Some(previous_boot.into()),
                profile_id: Some("profile".into()),
                health: BrowserHealth::Launching,
                pid: Some(std::process::id()),
                active_session_ids: vec!["session".into()],
                ..Default::default()
            },
        );
        state.sessions.insert(
            "session".into(),
            BrowserSession {
                id: "session".into(),
                boot_epoch: Some(previous_boot.into()),
                profile_id: Some("profile".into()),
                lease: LeaseState::Exclusive,
                browser_ids: vec!["browser".into()],
                ..Default::default()
            },
        );
        state.viewer_leases.insert(
            "viewer".into(),
            crate::native::service_model::ViewerLease {
                id: "viewer".into(),
                boot_epoch: Some(previous_boot.into()),
                state: "observing".into(),
                browser_id: Some("browser".into()),
                ..Default::default()
            },
        );
        store.save(&state).unwrap();
        let original_profiles = store.load().unwrap().profiles;

        reconcile_service_state_in_repository(&repository)
            .await
            .unwrap();

        let recovered = store.load().unwrap();
        assert_eq!(recovered.sessions["session"].lease, LeaseState::Expired);
        assert!(recovered.browsers["browser"].pid.is_none());
        assert!(recovered.browsers["browser"].active_session_ids.is_empty());
        assert_eq!(recovered.profiles, original_profiles);
        assert_eq!(recovered.viewer_leases["viewer"].state, "expired");
        assert_eq!(
            recovered.viewer_leases["viewer"]
                .last_viewer_event
                .as_deref(),
            Some("previous_local_boot")
        );
        agent_browser_service_model::validate_service_state_invariants(&recovered).unwrap();
        reconcile_service_state_in_repository(&repository)
            .await
            .unwrap();
        let repeated = store.load().unwrap();
        assert_eq!(repeated.sessions, recovered.sessions);
        assert_eq!(repeated.browsers, recovered.browsers);
        assert_eq!(repeated.viewer_leases, recovered.viewer_leases);
        fs::remove_dir_all(home).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn previous_boot_reconciliation_requires_current_vacancy_and_known_local_origin() {
        use crate::native::service_model::{BrowserProfile, ViewerLease};
        use crate::native::service_profile_acquisition::lifecycle_replacement_decision;
        use crate::runtime_owner_transfer::RuntimeLaneLifecycleState;

        let home = temp_home("service-boot-occupancy-reconciliation");
        let profile_root = home.join("profile");
        fs::create_dir_all(&profile_root).unwrap();
        let profile_lock = profile_root.join("SingletonLock");
        fs::write(&profile_lock, b"new or unverified occupant").unwrap();
        let previous_boot = "linux:previous-fixture-boot";
        let current_boot = crate::process_identity::current_boot_epoch().unwrap();
        let local_host = crate::process_identity::current_boot_host_id().unwrap();
        let mut state = closing_runtime_lifecycle_state(&profile_root, std::process::id());
        state.boot_hosts.insert(previous_boot.into(), local_host);
        state
            .boot_hosts
            .insert("linux:foreign-fixture-boot".into(), "foreign-host".into());
        let browser_id = "browser-closing";
        let profile_id = "profile-closing";
        let mut registry =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        registry
            .lifecycle_rows
            .get_mut(browser_id)
            .unwrap()
            .boot_epoch = Some(previous_boot.into());
        drop(registry);

        state.browsers.insert(
            browser_id.into(),
            BrowserProcess {
                id: browser_id.into(),
                boot_epoch: Some(previous_boot.into()),
                profile_id: Some(profile_id.into()),
                health: BrowserHealth::Launching,
                pid: Some(std::process::id()),
                ..Default::default()
            },
        );
        for (id, boot) in [
            ("survivor", current_boot.as_str()),
            ("foreign", "linux:foreign-fixture-boot"),
            ("unknown", "linux:unknown-fixture-boot"),
        ] {
            state.profiles.insert(
                id.into(),
                BrowserProfile {
                    id: id.into(),
                    ..Default::default()
                },
            );
            state.browsers.insert(
                id.into(),
                BrowserProcess {
                    id: id.into(),
                    boot_epoch: Some(boot.into()),
                    profile_id: Some(id.into()),
                    health: BrowserHealth::Launching,
                    pid: Some(std::process::id()),
                    active_session_ids: vec![id.into()],
                    ..Default::default()
                },
            );
            state.sessions.insert(
                id.into(),
                BrowserSession {
                    id: id.into(),
                    boot_epoch: Some(boot.into()),
                    profile_id: Some(id.into()),
                    lease: LeaseState::Exclusive,
                    browser_ids: vec![id.into()],
                    ..Default::default()
                },
            );
        }
        for (id, boot) in [
            ("foreign", "linux:foreign-fixture-boot"),
            ("unknown", "linux:unknown-fixture-boot"),
        ] {
            state.viewer_leases.insert(
                id.into(),
                ViewerLease {
                    id: id.into(),
                    boot_epoch: Some(boot.into()),
                    state: "observing".into(),
                    ..Default::default()
                },
            );
        }

        reconcile_service_state(&mut state).await;
        let lifecycle = |state: &ServiceState| {
            state.runtime_owner_registry.lifecycle_records()[browser_id].lifecycle_state
        };
        assert_eq!(lifecycle(&state), RuntimeLaneLifecycleState::Closing);
        assert!(state.browsers[browser_id].pid.is_none());
        for id in ["survivor", "foreign", "unknown"] {
            assert_eq!(state.sessions[id].lease, LeaseState::Exclusive);
            assert_eq!(state.browsers[id].pid, Some(std::process::id()));
        }
        for id in ["foreign", "unknown"] {
            assert_eq!(state.viewer_leases[id].state, "observing");
        }
        let replacement = |state: &ServiceState| {
            lifecycle_replacement_decision(state.profiles.get(profile_id), state)
        };
        assert_eq!(replacement(&state)["replacementEligible"], false);

        fs::remove_file(&profile_lock).unwrap();
        reconcile_service_state(&mut state).await;
        assert_eq!(lifecycle(&state), RuntimeLaneLifecycleState::Terminal);
        assert_eq!(replacement(&state)["replacementEligible"], true);
        agent_browser_service_model::validate_service_state_invariants(&state).unwrap();

        fs::write(&profile_lock, b"occupied again after reconciliation").unwrap();
        assert_eq!(
            replacement(&state)["reason"],
            "profile_occupancy_unverified_after_reboot"
        );
        assert_eq!(replacement(&state)["replacementEligible"], false);
        fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn reconcile_service_state_in_repository_persists_summary() {
        let home = temp_home("service-health-reconcile-repository");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        store
            .save(&ServiceState {
                browsers: BTreeMap::from([(
                    "browser-1".to_string(),
                    BrowserProcess {
                        id: "browser-1".to_string(),
                        health: BrowserHealth::Ready,
                        active_session_ids: vec!["session-1".to_string()],
                        ..BrowserProcess::default()
                    },
                )]),
                sessions: BTreeMap::from([
                    (
                        "session-1".to_string(),
                        BrowserSession {
                            id: "session-1".to_string(),
                            browser_ids: vec!["browser-1".to_string()],
                            ..BrowserSession::default()
                        },
                    ),
                    (
                        "session-orphaned".to_string(),
                        BrowserSession {
                            id: "session-orphaned".to_string(),
                            lease: LeaseState::Exclusive,
                            browser_ids: vec!["browser-missing".to_string()],
                            ..BrowserSession::default()
                        },
                    ),
                ]),
                site_policies: BTreeMap::from([(
                    "google".to_string(),
                    SitePolicy {
                        id: "google".to_string(),
                        origin_pattern: "https://accounts.google.com".to_string(),
                        ..SitePolicy::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();

        let summary = reconcile_service_state_in_repository(&repository)
            .await
            .unwrap();

        let persisted = store.load().unwrap();
        assert_eq!(summary.browser_count, 1);
        assert_eq!(
            summary.expired_session_leases,
            vec!["session-orphaned".to_string()]
        );
        assert_eq!(
            persisted.sessions["session-orphaned"].lease,
            LeaseState::Expired
        );
        assert_eq!(
            persisted
                .reconciliation
                .as_ref()
                .map(|snapshot| snapshot.browser_count),
            Some(1)
        );
        assert!(persisted.site_policies.contains_key("google"));
        assert!(persisted
            .events
            .iter()
            .any(|event| event.kind == ServiceEventKind::Reconciliation));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repository_reconcile_persists_completed_closing_runtime_lifecycle() {
        use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};

        let home = temp_home("service-health-reconcile-closing-repository");
        let profile_root = home.join("profile");
        fs::create_dir_all(&profile_root).unwrap();
        let absent_process_group = (2_000_000..2_001_000)
            .find(|process_group_id| !process_group_is_running(*process_group_id))
            .unwrap();
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        store
            .save(&closing_runtime_lifecycle_state(
                &profile_root,
                absent_process_group,
            ))
            .unwrap();

        reconcile_service_state_in_repository(&repository)
            .await
            .unwrap();

        let persisted = store.load().unwrap();
        let lifecycle = &persisted.runtime_owner_registry.lifecycle_records()["browser-closing"];
        assert_eq!(
            lifecycle.lifecycle_state,
            RuntimeLaneLifecycleState::Terminal
        );
        assert_eq!(
            lifecycle.cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
        assert_eq!(
            lifecycle.terminal_evidence,
            vec![
                format!("service_reconcile_process_group_absent:{absent_process_group}"),
                "service_reconcile_profile_lock_absent".to_string(),
            ]
        );
        let _ = fs::remove_dir_all(home);
    }

    #[test]
    fn reconcile_invalidates_and_restores_route_pool_entries_with_display_sockets() {
        let ready = json!({
            "state": "ready",
            "component": "rdp_route_readiness",
            "observedAt": "2026-07-21T23:55:00Z",
        });
        let route_entry =
            |id: &str, route_id: &str, display_name: &str, state: &str| RoutePoolEntry {
                id: id.to_string(),
                provider: ViewStreamProvider::RdpGateway,
                route_id: route_id.to_string(),
                frame_url: Some(format!(
                    "http://127.0.0.1:8080/guacamole/#/client/{route_id}"
                )),
                target: json!({ "displayName": display_name }),
                state: state.to_string(),
                current_route_allocation_id: (state == "checked_out").then(|| route_id.to_string()),
                readiness: Some(ready.clone()),
                ..RoutePoolEntry::default()
            };
        let mut state = ServiceState {
            route_pool: BTreeMap::from([
                (
                    "guacamole-rdp-a".to_string(),
                    route_entry("guacamole-rdp-a", "guacamole:4", ":10", "checked_out"),
                ),
                (
                    "guacamole-rdp-b".to_string(),
                    route_entry("guacamole-rdp-b", "guacamole:5", ":11", "available"),
                ),
            ]),
            remote_view_routes: BTreeMap::from([(
                "guacamole:4".to_string(),
                RemoteViewRoute {
                    id: "guacamole:4".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    state: "ready".to_string(),
                    readiness: Some(ready.clone()),
                    ..RemoteViewRoute::default()
                },
            )]),
            ..ServiceState::default()
        };

        let invalidated = reconcile_remote_view_state_with_display_probe(
            &mut state,
            |_display_name| false,
            false,
        );

        assert_eq!(invalidated.unavailable_route_pool_entries, 2);
        assert_eq!(invalidated.restored_route_pool_entries, 0);
        for entry_id in ["guacamole-rdp-a", "guacamole-rdp-b"] {
            let entry = &state.route_pool[entry_id];
            assert_eq!(entry.state, "unavailable");
            assert_eq!(
                entry
                    .readiness
                    .as_ref()
                    .and_then(|value| value.get("reason"))
                    .and_then(Value::as_str),
                Some("route_display_socket_missing")
            );
        }
        assert_eq!(state.remote_view_routes["guacamole:4"].state, "orphaned");
        assert_eq!(
            state.remote_view_routes["guacamole:4"]
                .readiness
                .as_ref()
                .and_then(|value| value.get("component"))
                .and_then(Value::as_str),
            Some("route_display")
        );

        for (entry_id, route_id) in [
            ("guacamole-rdp-a", "guacamole:4"),
            ("guacamole-rdp-b", "guacamole:5"),
        ] {
            let intent = super::super::remote_view::normalize_remote_view_open_intent(&json!({
                "action": "remote_view_open",
                "routePoolEntryId": entry_id,
                "routeId": route_id,
                "dryRun": true,
            }))
            .unwrap();
            let error = super::super::remote_view::plan_remote_view_acquisition(
                &state,
                &intent,
                None,
                "session:boot-smoke",
                "boot-smoke",
            )
            .unwrap_err();
            assert!(error.starts_with("route_pool_entry_unavailable:"));
        }

        let restored =
            reconcile_remote_view_state_with_display_probe(&mut state, |_display_name| true, false);

        assert_eq!(restored.unavailable_route_pool_entries, 0);
        assert_eq!(restored.restored_route_pool_entries, 2);
        for entry_id in ["guacamole-rdp-a", "guacamole-rdp-b"] {
            let entry = &state.route_pool[entry_id];
            assert_eq!(entry.state, "available");
            assert_eq!(entry.current_route_allocation_id, None);
            assert_eq!(
                entry
                    .readiness
                    .as_ref()
                    .and_then(|value| value.get("state"))
                    .and_then(Value::as_str),
                Some("ready")
            );
        }

        let restored_intent =
            super::super::remote_view::normalize_remote_view_open_intent(&json!({
                "action": "remote_view_open",
                "routePoolEntryId": "guacamole-rdp-b",
                "routeId": "guacamole:5",
                "dryRun": true,
            }))
            .unwrap();
        let restored_plan = super::super::remote_view::plan_remote_view_acquisition(
            &state,
            &restored_intent,
            None,
            "session:boot-smoke",
            "boot-smoke",
        )
        .unwrap();
        assert_eq!(
            restored_plan.selected_route_pool_entry_id.as_deref(),
            Some("guacamole-rdp-b")
        );
    }

    #[tokio::test]
    async fn reconcile_orphans_remote_view_state_for_unavailable_browser() {
        let mut state = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::ProcessExited,
                    display_allocation_id: Some("display-1".to_string()),
                    view_streams: vec![ViewStream {
                        id: "remote-headed-view".to_string(),
                        route_id: Some("route-1".to_string()),
                        display_allocation_id: Some("display-1".to_string()),
                        viewer_lease_ids: vec!["lease-1".to_string()],
                        controller_lease_id: Some("lease-1".to_string()),
                        controller_epoch: 5,
                        ..ViewStream::default()
                    }],
                    ..BrowserProcess::default()
                },
            )]),
            display_allocations: BTreeMap::from([(
                "display-1".to_string(),
                DisplayAllocation {
                    id: "display-1".to_string(),
                    owner_browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    route_ids: vec!["route-1".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-1".to_string(),
                RemoteViewRoute {
                    id: "route-1".to_string(),
                    display_allocation_id: Some("display-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    viewer_lease_ids: vec!["lease-1".to_string()],
                    controller_lease_id: Some("lease-1".to_string()),
                    controller_epoch: 5,
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "route-pool-1".to_string(),
                RoutePoolEntry {
                    id: "route-pool-1".to_string(),
                    route_id: "route-1".to_string(),
                    state: "checked_out".to_string(),
                    current_route_allocation_id: Some("route-1".to_string()),
                    target: json!({ "displayName": ":11" }),
                    ..RoutePoolEntry::default()
                },
            )]),
            viewer_leases: BTreeMap::from([(
                "lease-1".to_string(),
                ViewerLease {
                    id: "lease-1".to_string(),
                    route_id: Some("route-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    state: "observing".to_string(),
                    ..ViewerLease::default()
                },
            )]),
            ..ServiceState::default()
        };

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(summary.browser_count, 0);
        assert_eq!(state.display_allocations["display-1"].state, "orphaned");
        assert_eq!(state.remote_view_routes["route-1"].state, "orphaned");
        assert_eq!(state.route_pool["route-pool-1"].state, "available");
        assert_eq!(
            state.route_pool["route-pool-1"].current_route_allocation_id,
            None
        );
        assert_eq!(state.viewer_leases["lease-1"].state, "disconnected");
        assert!(state.remote_view_routes["route-1"]
            .viewer_lease_ids
            .is_empty());
        assert!(state.remote_view_routes["route-1"]
            .controller_lease_id
            .is_none());
        assert_eq!(state.remote_view_routes["route-1"].controller_epoch, 6);
        assert!(!state.browsers.contains_key("browser-1"));
        assert!(!state.browser_process_identities.contains_key("browser-1"));
        let remote_view = &state.events.last().unwrap().details.as_ref().unwrap()["remoteView"];
        assert_eq!(remote_view["orphanedDisplayAllocations"], 1);
        assert_eq!(remote_view["orphanedRoutes"], 1);
        assert_eq!(remote_view["releasedRoutePoolEntries"], 1);
        assert_eq!(remote_view["releasedViewerLeases"], 1);
        assert_eq!(remote_view["clearedControllerLeases"], 1);
    }

    fn inactive_acquisition_quarantine_state() -> ServiceState {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        ServiceState {
            display_allocations: BTreeMap::from([(
                "display-1".to_string(),
                DisplayAllocation {
                    id: "display-1".to_string(),
                    owner_browser_id: Some("browser-1".to_string()),
                    owner_session_id: Some("session-1".to_string()),
                    state: "orphaned".to_string(),
                    route_ids: vec!["route-1".to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-1".to_string(),
                RemoteViewRoute {
                    id: "route-1".to_string(),
                    display_allocation_id: Some("display-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    session_id: Some("session-1".to_string()),
                    state: "orphaned".to_string(),
                    ..RemoteViewRoute::default()
                },
            )]),
            route_pool: BTreeMap::from([(
                "route-pool-1".to_string(),
                RoutePoolEntry {
                    id: "route-pool-1".to_string(),
                    route_id: "route-1".to_string(),
                    state: "available".to_string(),
                    current_route_allocation_id: None,
                    ..RoutePoolEntry::default()
                },
            )]),
            remote_view_acquisition_leases: BTreeMap::from([(
                acquisition_lease_id.to_string(),
                RemoteViewAcquisitionLease {
                    id: acquisition_lease_id.to_string(),
                    browser_id: "browser-1".to_string(),
                    session_id: "session-1".to_string(),
                    route_id: "route-1".to_string(),
                    display_allocation_id: "display-1".to_string(),
                    route_pool_entry_id: Some("route-pool-1".to_string()),
                    state: "failed".to_string(),
                    phase: "rollback_incomplete".to_string(),
                    failure_reason: Some("focus_timeout".to_string()),
                    cleanup: Some(json!({
                        "state": "quarantined",
                        "quarantine": {
                            "active": true,
                            "reason": "rollback_incomplete",
                        },
                    })),
                    ..RemoteViewAcquisitionLease::default()
                },
            )]),
            ..ServiceState::default()
        }
    }

    #[tokio::test]
    async fn reconcile_closes_inactive_acquisition_quarantine_after_resources_are_orphaned() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(state.remote_view_routes["route-1"].state, "released");
        assert_eq!(state.display_allocations["display-1"].state, "released");
        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            1
        );
        let acquisition = &state.remote_view_acquisition_leases[acquisition_lease_id];
        assert_eq!(acquisition.state, "failed");
        assert_eq!(acquisition.phase, "rollback_complete");
        assert_eq!(acquisition.failure_reason.as_deref(), Some("focus_timeout"));
        assert!(acquisition
            .cleanup
            .as_ref()
            .is_some_and(|cleanup| cleanup.get("quarantine").is_none()));
    }

    #[tokio::test]
    async fn reconcile_closes_quarantine_after_exact_prior_route_and_display_are_restored() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();
        let prior_route = RemoteViewRoute {
            browser_id: Some("browser-prior".to_string()),
            session_id: Some("session-prior".to_string()),
            ..state.remote_view_routes["route-1"].clone()
        };
        let prior_display = DisplayAllocation {
            owner_browser_id: Some("browser-prior".to_string()),
            owner_session_id: Some("session-prior".to_string()),
            profile_id: Some("profile-prior".to_string()),
            ..state.display_allocations["display-1"].clone()
        };
        state
            .remote_view_routes
            .insert("route-1".to_string(), prior_route.clone());
        state
            .display_allocations
            .insert("display-1".to_string(), prior_display.clone());
        let acquisition = state
            .remote_view_acquisition_leases
            .get_mut(acquisition_lease_id)
            .unwrap();
        acquisition.previous_remote_view_route = Some(prior_route);
        acquisition.previous_display_allocation = Some(prior_display);
        acquisition.cleanup = Some(json!({
            "state": "rollback_incomplete",
            "restoredRemoteViewRoute": true,
            "restoredDisplayAllocation": true,
            "quarantine": { "state": "active" }
        }));
        state.remote_view_handoffs.insert(
            "handoff-prior".to_string(),
            RemoteViewHandoff {
                id: "handoff-prior".to_string(),
                state: "ready".to_string(),
                browser_id: Some("browser-prior".to_string()),
                last_route_id: Some("route-1".to_string()),
                last_display_allocation_id: Some("display-1".to_string()),
                ..RemoteViewHandoff::default()
            },
        );
        state.remote_view_acquisition_leases.insert(
            "pending-prior-route".to_string(),
            RemoteViewAcquisitionLease {
                id: "pending-prior-route".to_string(),
                browser_id: "browser-abandoned".to_string(),
                session_id: "session-abandoned".to_string(),
                route_id: "route-1".to_string(),
                display_allocation_id: "display-1".to_string(),
                route_pool_entry_id: Some("route-pool-1".to_string()),
                state: "pending".to_string(),
                phase: "reserved".to_string(),
                created_at: Some("2000-01-01T00:00:00Z".to_string()),
                ..RemoteViewAcquisitionLease::default()
            },
        );
        state.remote_view_acquisition_leases.insert(
            "completed-prior-route".to_string(),
            RemoteViewAcquisitionLease {
                id: "completed-prior-route".to_string(),
                browser_id: "browser-historical".to_string(),
                session_id: "session-historical".to_string(),
                route_id: "route-1".to_string(),
                display_allocation_id: "display-1".to_string(),
                route_pool_entry_id: Some("route-pool-1".to_string()),
                state: "completed".to_string(),
                phase: "checked_out".to_string(),
                ..RemoteViewAcquisitionLease::default()
            },
        );
        state.remote_view_acquisition_leases.insert(
            "pending-reused-display".to_string(),
            RemoteViewAcquisitionLease {
                id: "pending-reused-display".to_string(),
                browser_id: "browser-detached".to_string(),
                session_id: "session-detached".to_string(),
                route_id: "route-2".to_string(),
                display_allocation_id: "display-1".to_string(),
                route_pool_entry_id: Some("route-pool-2".to_string()),
                state: "pending".to_string(),
                phase: "reserved".to_string(),
                created_at: Some("2000-01-01T00:00:00Z".to_string()),
                ..RemoteViewAcquisitionLease::default()
            },
        );
        state.remote_view_routes.insert(
            "route-2".to_string(),
            RemoteViewRoute {
                id: "route-2".to_string(),
                display_allocation_id: Some("display-other".to_string()),
                browser_id: Some("browser-unrelated".to_string()),
                session_id: Some("session-unrelated".to_string()),
                state: "ready".to_string(),
                ..RemoteViewRoute::default()
            },
        );
        state.browsers.insert(
            "browser-unrelated".to_string(),
            BrowserProcess {
                id: "browser-unrelated".to_string(),
                health: BrowserHealth::Ready,
                ..BrowserProcess::default()
            },
        );
        state.remote_view_handoffs.insert(
            "handoff-unrelated".to_string(),
            RemoteViewHandoff {
                id: "handoff-unrelated".to_string(),
                state: "ready".to_string(),
                browser_id: Some("browser-unrelated".to_string()),
                session_name: Some("session-unrelated".to_string()),
                last_route_id: Some("route-2".to_string()),
                last_display_allocation_id: Some("display-other".to_string()),
                ..RemoteViewHandoff::default()
            },
        );

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            3
        );
        assert_eq!(state.remote_view_routes["route-1"].state, "released");
        assert_eq!(state.display_allocations["display-1"].state, "released");
        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_complete"
        );
        assert_eq!(
            state.remote_view_acquisition_leases["pending-prior-route"].phase,
            "rollback_complete"
        );
        assert_eq!(
            state.remote_view_acquisition_leases["pending-reused-display"].phase,
            "rollback_complete"
        );
    }

    #[tokio::test]
    async fn reconcile_preserves_fresh_detached_pending_acquisition() {
        let mut state = ServiceState {
            remote_view_acquisition_leases: BTreeMap::from([(
                "pending-fresh".to_string(),
                RemoteViewAcquisitionLease {
                    id: "pending-fresh".to_string(),
                    browser_id: "browser-fresh".to_string(),
                    session_id: "session-fresh".to_string(),
                    route_id: "route-fresh".to_string(),
                    display_allocation_id: "display-fresh".to_string(),
                    route_pool_entry_id: Some("pool-fresh".to_string()),
                    state: "pending".to_string(),
                    phase: "reserved".to_string(),
                    created_at: Some(chrono::Utc::now().to_rfc3339()),
                    ..RemoteViewAcquisitionLease::default()
                },
            )]),
            ..ServiceState::default()
        };

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            0
        );
        assert_eq!(
            state.remote_view_acquisition_leases["pending-fresh"].state,
            "pending"
        );
        assert_eq!(
            state.remote_view_acquisition_leases["pending-fresh"].phase,
            "reserved"
        );
    }

    #[tokio::test]
    async fn repository_reconcile_persists_acquisition_rollback_convergence() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let home = temp_home("service-health-acquisition-rollback-repository");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        store
            .save(&inactive_acquisition_quarantine_state())
            .unwrap();

        let summary = reconcile_service_state_in_repository(&repository)
            .await
            .unwrap();

        let persisted = store.load().unwrap();
        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            1
        );
        assert_eq!(
            persisted.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_complete"
        );
        assert_eq!(persisted.remote_view_routes["route-1"].state, "released");
        assert_eq!(persisted.display_allocations["display-1"].state, "released");
        let _ = fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn reconcile_preserves_restored_prior_owner_quarantine_when_prior_browser_is_live() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();
        let prior_route = RemoteViewRoute {
            browser_id: Some("browser-prior".to_string()),
            session_id: Some("session-prior".to_string()),
            ..state.remote_view_routes["route-1"].clone()
        };
        let prior_display = DisplayAllocation {
            owner_browser_id: Some("browser-prior".to_string()),
            owner_session_id: Some("session-prior".to_string()),
            ..state.display_allocations["display-1"].clone()
        };
        state
            .remote_view_routes
            .insert("route-1".to_string(), prior_route.clone());
        state
            .display_allocations
            .insert("display-1".to_string(), prior_display.clone());
        state.browsers.insert(
            "browser-prior".to_string(),
            BrowserProcess {
                id: "browser-prior".to_string(),
                health: BrowserHealth::Ready,
                ..BrowserProcess::default()
            },
        );
        let acquisition = state
            .remote_view_acquisition_leases
            .get_mut(acquisition_lease_id)
            .unwrap();
        acquisition.previous_remote_view_route = Some(prior_route);
        acquisition.previous_display_allocation = Some(prior_display);
        acquisition.cleanup = Some(json!({
            "restoredRemoteViewRoute": true,
            "restoredDisplayAllocation": true,
            "quarantine": { "state": "active" }
        }));

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            0
        );
        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_incomplete"
        );
    }

    #[tokio::test]
    async fn reconcile_preserves_acquisition_quarantine_with_active_viewer() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();
        state.viewer_leases.insert(
            "viewer-1".to_string(),
            ViewerLease {
                id: "viewer-1".to_string(),
                route_id: Some("route-1".to_string()),
                browser_id: Some("browser-1".to_string()),
                state: "observing".to_string(),
                ..ViewerLease::default()
            },
        );

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(state.remote_view_routes["route-1"].state, "orphaned");
        assert_eq!(state.display_allocations["display-1"].state, "orphaned");
        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_incomplete"
        );
        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            0
        );
    }

    #[tokio::test]
    async fn reconcile_preserves_acquisition_quarantine_with_active_route_checkout() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();
        state.route_pool.get_mut("route-pool-1").unwrap().state = "checked_out".to_string();
        state
            .route_pool
            .get_mut("route-pool-1")
            .unwrap()
            .current_route_allocation_id = Some("route-1".to_string());

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_incomplete"
        );
        assert_eq!(
            summary.remote_view_repair.completed_acquisition_rollbacks,
            0
        );
    }

    #[tokio::test]
    async fn reconcile_inactive_acquisition_quarantine_is_idempotent() {
        let acquisition_lease_id = "remote-view-open-session-1-route-1";
        let mut state = inactive_acquisition_quarantine_state();

        let first = reconcile_service_state(&mut state).await;
        let first_cleanup = state.remote_view_acquisition_leases[acquisition_lease_id]
            .cleanup
            .clone();
        let second = reconcile_service_state(&mut state).await;

        assert_eq!(first.remote_view_repair.completed_acquisition_rollbacks, 1);
        assert_eq!(second.remote_view_repair.completed_acquisition_rollbacks, 0);
        assert_eq!(state.remote_view_routes["route-1"].state, "released");
        assert_eq!(state.display_allocations["display-1"].state, "released");
        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].phase,
            "rollback_complete"
        );
        assert_eq!(
            state.remote_view_acquisition_leases[acquisition_lease_id].cleanup,
            first_cleanup
        );
    }

    #[test]
    fn reconcile_disconnects_ownerless_viewer_and_releases_ghost_active_slot() {
        let route_id = "route-1";
        let display_id = "display-1";
        let browser_id = "browser-closed";
        let lease_id = "viewer-stale";
        let mut active_slot =
            PresentationSlot::warm_idle("slot-1").with_binding(route_id, display_id);
        active_slot.state = PresentationSlotState::Active;
        active_slot.browser_id = Some(browser_id.to_string());

        let state = ServiceState {
            display_allocations: BTreeMap::from([(
                display_id.to_string(),
                DisplayAllocation {
                    id: display_id.to_string(),
                    state: "ready".to_string(),
                    route_ids: vec![route_id.to_string()],
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                route_id.to_string(),
                RemoteViewRoute {
                    id: route_id.to_string(),
                    display_allocation_id: Some(display_id.to_string()),
                    browser_id: None,
                    state: "ready".to_string(),
                    viewer_lease_ids: vec![lease_id.to_string()],
                    ..RemoteViewRoute::default()
                },
            )]),
            viewer_leases: BTreeMap::from([(
                lease_id.to_string(),
                ViewerLease {
                    id: lease_id.to_string(),
                    route_id: Some(route_id.to_string()),
                    browser_id: Some(browser_id.to_string()),
                    state: "observing".to_string(),
                    ..ViewerLease::default()
                },
            )]),
            presentation_capacity: Some(
                PresentationCapacityAuthority::new(
                    PresentationCapacityConfig {
                        warm_minimum: 1,
                        hard_maximum: 1,
                        human_priority_reserve: 0,
                        recovery_reserve: 0,
                        max_queue_depth: 8,
                    },
                    vec![active_slot],
                )
                .unwrap(),
            ),
            ..ServiceState::default()
        };

        let before = state;
        let mut reconciled = before.clone();
        let repair = reconcile_remote_view_state_with_display_probe(
            &mut reconciled,
            |_display_name| true,
            false,
        );
        let mut target = before.clone();
        merge_reconciled_service_state(&mut target, &before, &reconciled);

        assert_eq!(repair.released_viewer_leases, 1);
        assert_eq!(target.viewer_leases[lease_id].state, "disconnected");
        assert!(target.remote_view_routes[route_id]
            .viewer_lease_ids
            .is_empty());
        let slot = &target.presentation_capacity.as_ref().unwrap().slots()[0];
        assert_eq!(slot.state, PresentationSlotState::WarmIdle);
        assert_eq!(slot.browser_id, None);

        let mut concurrently_leased = before.clone();
        let capacity = concurrently_leased.presentation_capacity.as_ref().unwrap();
        let config = *capacity.config();
        let mut slots = capacity.slots().to_vec();
        slots[0].lease_request_id = Some("recovery-started-concurrently".to_string());
        slots[0].lease_priority =
            Some(crate::native::presentation_capacity::PresentationPriority::Recovery);
        concurrently_leased.presentation_capacity = Some(
            crate::native::presentation_capacity::PresentationCapacityAuthority::new(config, slots)
                .unwrap(),
        );
        merge_reconciled_service_state(&mut concurrently_leased, &before, &reconciled);
        let slot = &concurrently_leased
            .presentation_capacity
            .as_ref()
            .unwrap()
            .slots()[0];
        assert_eq!(slot.state, PresentationSlotState::Active);
        assert_eq!(
            slot.lease_request_id.as_deref(),
            Some("recovery-started-concurrently")
        );
    }

    #[tokio::test]
    async fn reconcile_expires_remote_viewer_leases_without_releasing_healthy_route() {
        let mut state = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::Ready,
                    display_allocation_id: Some("display-1".to_string()),
                    ..BrowserProcess::default()
                },
            )]),
            display_allocations: BTreeMap::from([(
                "display-1".to_string(),
                DisplayAllocation {
                    id: "display-1".to_string(),
                    owner_browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-1".to_string(),
                RemoteViewRoute {
                    id: "route-1".to_string(),
                    display_allocation_id: Some("display-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    viewer_lease_ids: vec!["expired-lease".to_string(), "active-lease".to_string()],
                    controller_lease_id: Some("expired-lease".to_string()),
                    controller_epoch: 3,
                    ..RemoteViewRoute::default()
                },
            )]),
            viewer_leases: BTreeMap::from([
                (
                    "expired-lease".to_string(),
                    ViewerLease {
                        id: "expired-lease".to_string(),
                        route_id: Some("route-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "controlling".to_string(),
                        expires_at: Some("2000-01-01T00:00:00Z".to_string()),
                        ..ViewerLease::default()
                    },
                ),
                (
                    "active-lease".to_string(),
                    ViewerLease {
                        id: "active-lease".to_string(),
                        route_id: Some("route-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "observing".to_string(),
                        ..ViewerLease::default()
                    },
                ),
            ]),
            ..ServiceState::default()
        };

        reconcile_service_state(&mut state).await;

        assert_eq!(state.display_allocations["display-1"].state, "ready");
        assert_eq!(state.remote_view_routes["route-1"].state, "ready");
        assert_eq!(state.viewer_leases["expired-lease"].state, "expired");
        assert_eq!(state.viewer_leases["active-lease"].state, "observing");
        assert_eq!(
            state.remote_view_routes["route-1"].viewer_lease_ids,
            vec!["active-lease".to_string()]
        );
        assert!(state.remote_view_routes["route-1"]
            .controller_lease_id
            .is_none());
        assert_eq!(state.remote_view_routes["route-1"].controller_epoch, 4);
        let remote_view = &state.events.last().unwrap().details.as_ref().unwrap()["remoteView"];
        assert_eq!(remote_view["expiredViewerLeases"], 1);
        assert_eq!(remote_view["clearedControllerLeases"], 1);
    }

    #[test]
    fn terminal_viewer_rows_grow_across_reconcile_prune_and_reload() {
        use crate::native::service_store::{JsonServiceStateStore, ServiceStateStore};

        let mut state = ServiceState {
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::Ready,
                    display_allocation_id: Some("display-1".to_string()),
                    ..BrowserProcess::default()
                },
            )]),
            display_allocations: BTreeMap::from([(
                "display-1".to_string(),
                DisplayAllocation {
                    id: "display-1".to_string(),
                    owner_browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    ..DisplayAllocation::default()
                },
            )]),
            remote_view_routes: BTreeMap::from([(
                "route-1".to_string(),
                RemoteViewRoute {
                    id: "route-1".to_string(),
                    display_allocation_id: Some("display-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    state: "ready".to_string(),
                    viewer_lease_ids: vec!["expired-lease".to_string(), "active-lease".to_string()],
                    controller_lease_id: Some("expired-lease".to_string()),
                    controller_epoch: 3,
                    ..RemoteViewRoute::default()
                },
            )]),
            viewer_leases: BTreeMap::from([
                (
                    "expired-lease".to_string(),
                    ViewerLease {
                        id: "expired-lease".to_string(),
                        route_id: Some("route-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "controlling".to_string(),
                        expires_at: Some("2000-01-01T00:00:00Z".to_string()),
                        ..ViewerLease::default()
                    },
                ),
                (
                    "active-lease".to_string(),
                    ViewerLease {
                        id: "active-lease".to_string(),
                        route_id: Some("route-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "observing".to_string(),
                        ..ViewerLease::default()
                    },
                ),
            ]),
            ..ServiceState::default()
        };

        let home = temp_home("viewer-retention-inventory");
        let path = home.join("service").join("state.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let store = JsonServiceStateStore::new(&path);
        let baseline = reconcile_remote_view_state_with_display_probe(&mut state, |_| true, true);
        assert_eq!(baseline.expired_viewer_leases, 1);
        assert_eq!(
            state.remote_view_routes["route-1"].viewer_lease_ids,
            ["active-lease"]
        );

        for cycle in 1..=64 {
            let id = format!("viewer-{cycle:02}");
            state.viewer_leases.insert(
                id.clone(),
                ViewerLease {
                    id: id.clone(),
                    route_id: Some("route-1".into()),
                    browser_id: Some("browser-1".into()),
                    state: "observing".into(),
                    expires_at: Some("2000-01-01T00:00:00Z".into()),
                    ..ViewerLease::default()
                },
            );
            state
                .remote_view_routes
                .get_mut("route-1")
                .unwrap()
                .viewer_lease_ids
                .push(id.clone());
            let repair = reconcile_remote_view_state_with_display_probe(&mut state, |_| true, true);
            assert_eq!(repair.expired_viewer_leases, 1);
            assert_eq!(state.viewer_leases[&id].state, "expired");
            if matches!(cycle, 8 | 64) {
                crate::native::service_retained_state::automatically_prune_retained_service_state(
                    &mut state, true,
                );
                store.save(&state).unwrap();
                state = store.load().unwrap();
                assert_eq!(state.remote_view_routes["route-1"].state, "ready");
                assert_eq!(
                    state.remote_view_routes["route-1"].viewer_lease_ids,
                    ["active-lease"]
                );
                assert_eq!(state.viewer_leases["active-lease"].state, "observing");
                assert_eq!(state.viewer_leases["viewer-01"].state, "expired");
                assert_eq!(state.viewer_leases.len(), cycle + 2);
                assert_eq!(
                    state
                        .viewer_leases
                        .values()
                        .filter(|row| row.state == "expired")
                        .count(),
                    cycle + 1
                );
                eprintln!("cycles={cycle} active=1 expired={} compact_viewer_bytes={} primary_json_bytes={}",
                    cycle + 1,
                    serde_json::to_vec(&state.viewer_leases).unwrap().len(),
                    fs::metadata(&path).unwrap().len(),
                );
            }
        }
        fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn persisted_reconcile_preserves_overlapping_state_mutations() {
        let home = temp_home("service-reconcile-overlap");
        fs::create_dir_all(&home).unwrap();
        let guard = EnvGuard::new(&["HOME"]);
        guard.set("HOME", home.to_str().unwrap());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (version_requested_tx, version_requested_rx) = oneshot::channel();
        let (version_release_tx, version_release_rx) = oneshot::channel();
        let server = tokio::spawn(serve_cdp_version_and_list_with_delayed_version(
            listener,
            r#"[
                {"id":"page-1","type":"page","title":"Example","url":"https://example.com"}
            ]"#,
            version_requested_tx,
            version_release_rx,
        ));

        let store = JsonServiceStateStore::new(JsonServiceStateStore::default_path().unwrap());
        store
            .save(&ServiceState {
                browsers: BTreeMap::from([(
                    "browser-1".to_string(),
                    BrowserProcess {
                        id: "browser-1".to_string(),
                        health: BrowserHealth::Ready,
                        cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
                        active_session_ids: vec!["session-1".to_string()],
                        ..BrowserProcess::default()
                    },
                )]),
                sessions: BTreeMap::from([(
                    "session-1".to_string(),
                    BrowserSession {
                        id: "session-1".to_string(),
                        browser_ids: vec!["browser-1".to_string()],
                        ..BrowserSession::default()
                    },
                )]),
                display_allocations: BTreeMap::from([(
                    "display-1".to_string(),
                    DisplayAllocation {
                        id: "display-1".to_string(),
                        owner_browser_id: Some("browser-1".to_string()),
                        state: "ready".to_string(),
                        ..DisplayAllocation::default()
                    },
                )]),
                remote_view_routes: BTreeMap::from([(
                    "route-1".to_string(),
                    RemoteViewRoute {
                        id: "route-1".to_string(),
                        display_allocation_id: Some("display-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "ready".to_string(),
                        viewer_lease_ids: vec!["controller-a".to_string()],
                        controller_lease_id: Some("controller-a".to_string()),
                        controller_epoch: 1,
                        ..RemoteViewRoute::default()
                    },
                )]),
                viewer_leases: BTreeMap::from([(
                    "controller-a".to_string(),
                    ViewerLease {
                        id: "controller-a".to_string(),
                        route_id: Some("route-1".to_string()),
                        browser_id: Some("browser-1".to_string()),
                        state: "controlling".to_string(),
                        ..ViewerLease::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();

        let reconcile = tokio::spawn(async { reconcile_persisted_service_state().await });
        version_requested_rx.await.unwrap();

        mutate_default_service_state(|state| {
            state.jobs.insert(
                "job-overlap".to_string(),
                ServiceJob {
                    id: "job-overlap".to_string(),
                    action: "navigate".to_string(),
                    state: JobState::Queued,
                    ..ServiceJob::default()
                },
            );
            state.site_policies.insert(
                "google".to_string(),
                SitePolicy {
                    id: "google".to_string(),
                    origin_pattern: "https://accounts.google.com".to_string(),
                    ..SitePolicy::default()
                },
            );
            state.providers.insert(
                "manual".to_string(),
                ServiceProvider {
                    id: "manual".to_string(),
                    display_name: "Manual approval".to_string(),
                    ..ServiceProvider::default()
                },
            );
            state.events.push(ServiceEvent {
                id: "event-overlap".to_string(),
                kind: ServiceEventKind::IncidentAcknowledged,
                message: "operator acknowledged overlapping incident".to_string(),
                ..ServiceEvent::default()
            });
            state.viewer_leases.insert(
                "controller-b".to_string(),
                ViewerLease {
                    id: "controller-b".to_string(),
                    route_id: Some("route-1".to_string()),
                    browser_id: Some("browser-1".to_string()),
                    state: "controlling".to_string(),
                    ..ViewerLease::default()
                },
            );
            advance_route_controller_authority(state, "route-1", Some("controller-b".to_string()))?;
            state
                .remote_view_routes
                .get_mut("route-1")
                .expect("controller route exists")
                .viewer_lease_ids
                .push("controller-b".to_string());
            Ok(())
        })
        .unwrap();

        version_release_tx.send(()).unwrap();
        let summary = reconcile.await.unwrap().unwrap();
        server.await.unwrap();

        assert_eq!(summary.browser_count, 1);
        let persisted = store.load().unwrap();
        assert!(persisted.jobs.contains_key("job-overlap"));
        assert!(persisted.site_policies.contains_key("google"));
        assert!(persisted.providers.contains_key("manual"));
        assert!(persisted
            .events
            .iter()
            .any(|event| event.id == "event-overlap"));
        assert!(persisted
            .events
            .iter()
            .any(|event| event.kind == ServiceEventKind::Reconciliation));
        assert!(persisted.tabs.contains_key("target:page-1"));
        assert_eq!(
            persisted.remote_view_routes["route-1"]
                .controller_lease_id
                .as_deref(),
            Some("controller-b")
        );
        assert_eq!(persisted.remote_view_routes["route-1"].controller_epoch, 2);
        assert!(persisted.remote_view_routes["route-1"]
            .viewer_lease_ids
            .iter()
            .any(|id| id == "controller-b"));
        assert_eq!(
            persisted.sessions["session-1"].tab_ids,
            vec!["target:page-1".to_string()]
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn remote_headed_browser_record_upserts_private_display_allocation() {
        let home = temp_home("service-health-display-allocation");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());

        persist_service_browser_record_in_repository(
            &repository,
            "persist-session",
            BrowserHost::RemoteHeaded,
            BrowserHealth::Ready,
            Some(1234),
            Some("http://127.0.0.1:9222".to_string()),
            None,
            Some(ServiceLaunchMetadata {
                profile_id: Some("work".to_string()),
                browser_capability_launch: Some(serde_json::json!({
                    "browserBuild": "chromiumQ"
                })),
                view_streams: vec![ViewStream {
                    id: "remote-headed-view".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    control_input: Some(ControlInputProvider::ManualAttachedDesktop),
                    url: Some("/guacamole/#/client/browser-1".to_string()),
                    display_allocation_id: None,
                    ..ViewStream::default()
                }],
                display_isolation: Some("private_virtual_display".to_string()),
                display_name: Some(":91".to_string()),
                ..ServiceLaunchMetadata::default()
            }),
            None,
        )
        .unwrap();

        let state = store.load().unwrap();
        let browser = &state.browsers["session:persist-session"];
        let allocation_id = browser.display_allocation_id.as_ref().unwrap();
        assert_eq!(
            allocation_id,
            "display:private_virtual_display:session-persist-session"
        );
        assert_eq!(
            browser.view_streams[0].display_allocation_id.as_deref(),
            Some(allocation_id.as_str())
        );

        let allocation = &state.display_allocations[allocation_id];
        assert_eq!(allocation.display_name.as_deref(), Some(":91"));
        assert_eq!(allocation.display_isolation, "private_virtual_display");
        assert_eq!(
            allocation.owner_browser_id.as_deref(),
            Some("session:persist-session")
        );
        assert_eq!(
            allocation.owner_session_id.as_deref(),
            Some("persist-session")
        );
        assert_eq!(allocation.profile_id.as_deref(), Some("work"));
        assert_eq!(allocation.browser_build.as_deref(), Some("chromiumQ"));
        assert_eq!(allocation.host, Some(BrowserHost::RemoteHeaded));
        assert_eq!(allocation.state, "ready");
        assert_eq!(
            allocation.pid_hints.as_ref().unwrap()["browserPid"],
            serde_json::json!(1234)
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn route_bound_browser_record_uses_reserved_display_allocation_id() {
        let home = temp_home("service-health-route-display-allocation");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());

        persist_service_browser_record_in_repository(
            &repository,
            "route-session",
            BrowserHost::RemoteHeaded,
            BrowserHealth::Ready,
            Some(1234),
            Some("http://127.0.0.1:9222".to_string()),
            None,
            Some(ServiceLaunchMetadata {
                view_streams: vec![ViewStream {
                    id: "remote-headed-view".to_string(),
                    provider: ViewStreamProvider::RdpGateway,
                    display_allocation_id: Some("remote-view-display:guacamole-1".to_string()),
                    ..ViewStream::default()
                }],
                display_isolation: Some("shared_display".to_string()),
                display_name: Some(":10".to_string()),
                ..ServiceLaunchMetadata::default()
            }),
            None,
        )
        .unwrap();

        let state = store.load().unwrap();
        let browser = &state.browsers["session:route-session"];
        assert_eq!(
            browser.display_allocation_id.as_deref(),
            Some("remote-view-display:guacamole-1")
        );
        assert_eq!(
            browser.view_streams[0].display_allocation_id.as_deref(),
            Some("remote-view-display:guacamole-1")
        );
        let allocation = &state.display_allocations["remote-view-display:guacamole-1"];
        assert_eq!(allocation.display_name.as_deref(), Some(":10"));
        assert_eq!(
            allocation.owner_browser_id.as_deref(),
            Some("session:route-session")
        );
        assert_eq!(
            allocation.owner_session_id.as_deref(),
            Some("route-session")
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn protected_owner_projection_is_receipt_linked_observational_and_cleared_with_process() {
        let home = temp_home("service-health-protected-owner-projection");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        let projection = crate::native::service_model::ProtectedBrowserOwnerObservation {
            schema_version: "agent-browser.protected-browser-owner-observation.v1".to_string(),
            source: "protected_lease_authority_receipt".to_string(),
            operational_authority: false,
            authority_receipt_id: "effect-receipt:launch-1".to_string(),
            owner_id: "owner:protected-1".to_string(),
            owner_generation: 7,
            logical_browser_id: "browser:protected-1".to_string(),
            daemon_session_route: "protected-session".to_string(),
            process_instance_digest: format!("sha256:{}", "7".repeat(64)),
            process_pid: 43210,
            owner_revision: 9,
            observed_at: "2026-09-01T12:00:00Z".to_string(),
            freshness_expires_at: "2026-09-01T12:00:30Z".to_string(),
        };

        persist_service_browser_record_in_repository(
            &repository,
            "protected-session",
            BrowserHost::LocalHeaded,
            BrowserHealth::Ready,
            Some(43210),
            Some("http://127.0.0.1:9222".to_string()),
            None,
            Some(ServiceLaunchMetadata {
                profile_id: Some("protected-profile".to_string()),
                protected_browser_owner_observation: Some(projection.clone()),
                ..ServiceLaunchMetadata::default()
            }),
            None,
        )
        .unwrap();

        let persisted = store.load().unwrap();
        assert_eq!(
            persisted.protected_browser_owner_observations["session:protected-session"],
            projection
        );
        assert!(
            !persisted.protected_browser_owner_observations["session:protected-session"]
                .operational_authority
        );
        let mut removed = persisted.clone();
        remove_browser_operational_record(
            &mut removed,
            "session:protected-session",
            Some("protected-session"),
        );
        assert!(removed.protected_browser_owner_observations.is_empty());

        persist_service_browser_record_in_repository(
            &repository,
            "protected-session",
            BrowserHost::LocalHeaded,
            BrowserHealth::ProcessExited,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(store
            .load()
            .unwrap()
            .protected_browser_owner_observations
            .is_empty());

        let mut invalid_projection = projection;
        invalid_projection.process_instance_digest = format!("sha256:{}", "A".repeat(64));
        let error = persist_service_browser_record_in_repository(
            &repository,
            "protected-session",
            BrowserHost::LocalHeaded,
            BrowserHealth::Ready,
            Some(43210),
            Some("http://127.0.0.1:9222".to_string()),
            None,
            Some(ServiceLaunchMetadata {
                profile_id: Some("protected-profile".to_string()),
                protected_browser_owner_observation: Some(invalid_projection),
                ..ServiceLaunchMetadata::default()
            }),
            None,
        )
        .unwrap_err();
        assert_eq!(error, "protected_browser_owner_observation_invalid");
        assert!(store
            .load()
            .unwrap()
            .protected_browser_owner_observations
            .is_empty());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn private_display_allocation_ids_are_scoped_per_session() {
        let home = temp_home("service-health-display-allocation-distinct");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());

        for session_id in ["browser-a", "browser-b"] {
            persist_service_browser_record_in_repository(
                &repository,
                session_id,
                BrowserHost::RemoteHeaded,
                BrowserHealth::Ready,
                Some(1234),
                Some("http://127.0.0.1:9222".to_string()),
                None,
                Some(ServiceLaunchMetadata {
                    profile_id: Some(format!("work-{session_id}")),
                    view_streams: vec![ViewStream {
                        id: format!("view-{session_id}"),
                        provider: ViewStreamProvider::RdpGateway,
                        display_allocation_id: None,
                        ..ViewStream::default()
                    }],
                    display_isolation: Some("private_virtual_display".to_string()),
                    display_name: Some(":91".to_string()),
                    ..ServiceLaunchMetadata::default()
                }),
                None,
            )
            .unwrap();
        }

        let state = store.load().unwrap();
        let browser_a = &state.browsers["session:browser-a"];
        let browser_b = &state.browsers["session:browser-b"];
        assert_ne!(
            browser_a.display_allocation_id,
            browser_b.display_allocation_id
        );
        assert_eq!(
            browser_a.display_allocation_id.as_deref(),
            Some("display:private_virtual_display:session-browser-a")
        );
        assert_eq!(
            browser_b.display_allocation_id.as_deref(),
            Some("display:private_virtual_display:session-browser-b")
        );
        assert_eq!(state.display_allocations.len(), 2);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn close_releases_only_owned_display_allocation() {
        let home = temp_home("service-health-close-display-release");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        let browser_a = "session:browser-a".to_string();
        let browser_b = "session:browser-b".to_string();
        let allocation_a = "display:private_virtual_display:session-browser-a".to_string();
        let allocation_b = "display:private_virtual_display:session-browser-b".to_string();
        store
            .save(&ServiceState {
                browsers: BTreeMap::from([
                    (
                        browser_a.clone(),
                        BrowserProcess {
                            id: browser_a.clone(),
                            host: BrowserHost::RemoteHeaded,
                            health: BrowserHealth::Ready,
                            display_isolation: Some("private_virtual_display".to_string()),
                            display_name: Some(":91".to_string()),
                            display_allocation_id: Some(allocation_a.clone()),
                            active_session_ids: vec!["browser-a".to_string()],
                            ..BrowserProcess::default()
                        },
                    ),
                    (
                        browser_b.clone(),
                        BrowserProcess {
                            id: browser_b.clone(),
                            host: BrowserHost::RemoteHeaded,
                            health: BrowserHealth::Ready,
                            display_isolation: Some("private_virtual_display".to_string()),
                            display_name: Some(":92".to_string()),
                            display_allocation_id: Some(allocation_b.clone()),
                            active_session_ids: vec!["browser-b".to_string()],
                            ..BrowserProcess::default()
                        },
                    ),
                ]),
                display_allocations: BTreeMap::from([
                    (
                        allocation_a.clone(),
                        DisplayAllocation {
                            id: allocation_a.clone(),
                            display_name: Some(":91".to_string()),
                            display_isolation: "private_virtual_display".to_string(),
                            owner_browser_id: Some(browser_a.clone()),
                            owner_session_id: Some("browser-a".to_string()),
                            state: "ready".to_string(),
                            route_ids: vec!["guacamole:4".to_string()],
                            ..DisplayAllocation::default()
                        },
                    ),
                    (
                        allocation_b.clone(),
                        DisplayAllocation {
                            id: allocation_b.clone(),
                            display_name: Some(":92".to_string()),
                            display_isolation: "private_virtual_display".to_string(),
                            owner_browser_id: Some(browser_b.clone()),
                            owner_session_id: Some("browser-b".to_string()),
                            state: "ready".to_string(),
                            ..DisplayAllocation::default()
                        },
                    ),
                ]),
                remote_view_routes: BTreeMap::from([(
                    "guacamole:4".to_string(),
                    RemoteViewRoute {
                        id: "guacamole:4".to_string(),
                        provider: ViewStreamProvider::RdpGateway,
                        display_allocation_id: Some(allocation_a.clone()),
                        browser_id: Some(browser_a.clone()),
                        session_id: Some("browser-a".to_string()),
                        state: "ready".to_string(),
                        viewer_lease_ids: vec!["viewer:guacamole:4:a".to_string()],
                        controller_lease_id: Some("viewer:guacamole:4:a".to_string()),
                        ..RemoteViewRoute::default()
                    },
                )]),
                route_pool: BTreeMap::from([(
                    "pool-a".to_string(),
                    RoutePoolEntry {
                        id: "pool-a".to_string(),
                        provider: ViewStreamProvider::RdpGateway,
                        route_id: "guacamole:4".to_string(),
                        state: "checked_out".to_string(),
                        current_route_allocation_id: Some("guacamole:4".to_string()),
                        ..RoutePoolEntry::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();

        persist_closed_browser_health_in_repository(
            &repository,
            "browser-a",
            Some(&BrowserShutdownOutcome {
                polite_close_attempted: true,
                polite_close_succeeded: true,
                ..BrowserShutdownOutcome::default()
            }),
        )
        .unwrap();

        let state = store.load().unwrap();
        assert!(!state.browsers.contains_key(&browser_a));
        let released = &state.display_allocations[&allocation_a];
        assert_eq!(released.state, "released");
        assert_eq!(
            released.readiness.as_ref().unwrap()["reason"],
            "operator_requested_close"
        );
        assert!(released.route_ids.is_empty());
        assert_eq!(state.remote_view_routes["guacamole:4"].state, "released");
        assert_eq!(state.route_pool["pool-a"].state, "available");
        assert_eq!(state.route_pool["pool-a"].current_route_allocation_id, None);
        assert_eq!(state.display_allocations[&allocation_b].state, "ready");
        assert_eq!(state.browsers[&browser_b].health, BrowserHealth::Ready);

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn close_releases_session_owned_route_after_process_exit_removed_browser() {
        let home = temp_home("service-health-close-after-process-exit");
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        let browser_id = "session:browser-a".to_string();
        let allocation_id = "remote-view-display:13".to_string();
        let route_id = "guacamole:3".to_string();
        let pool_entry_id = "guacamole-rdp-a".to_string();
        store
            .save(&ServiceState {
                display_allocations: BTreeMap::from([(
                    allocation_id.clone(),
                    DisplayAllocation {
                        id: allocation_id.clone(),
                        owner_browser_id: Some(browser_id.clone()),
                        owner_session_id: Some("browser-a".to_string()),
                        state: "orphaned".to_string(),
                        route_ids: vec![route_id.clone()],
                        ..DisplayAllocation::default()
                    },
                )]),
                remote_view_routes: BTreeMap::from([(
                    route_id.clone(),
                    RemoteViewRoute {
                        id: route_id.clone(),
                        provider: ViewStreamProvider::RdpGateway,
                        display_allocation_id: Some(allocation_id.clone()),
                        browser_id: Some(browser_id.clone()),
                        session_id: Some("browser-a".to_string()),
                        state: "orphaned".to_string(),
                        last_provider_event: Some("display_allocation_unavailable".to_string()),
                        ..RemoteViewRoute::default()
                    },
                )]),
                route_pool: BTreeMap::from([(
                    pool_entry_id.clone(),
                    RoutePoolEntry {
                        id: pool_entry_id.clone(),
                        provider: ViewStreamProvider::RdpGateway,
                        route_id: route_id.clone(),
                        state: "checked_out".to_string(),
                        current_route_allocation_id: Some(route_id.clone()),
                        ..RoutePoolEntry::default()
                    },
                )]),
                ..ServiceState::default()
            })
            .unwrap();

        persist_closed_browser_health_in_repository(
            &repository,
            "browser-a",
            Some(&BrowserShutdownOutcome {
                polite_close_attempted: true,
                polite_close_succeeded: true,
                ..BrowserShutdownOutcome::default()
            }),
        )
        .unwrap();

        let state = store.load().unwrap();
        assert!(!state.browsers.contains_key(&browser_id));
        assert_eq!(state.display_allocations[&allocation_id].state, "released");
        assert!(state.display_allocations[&allocation_id]
            .route_ids
            .is_empty());
        assert_eq!(state.remote_view_routes[&route_id].state, "released");
        assert_eq!(
            state.remote_view_routes[&route_id]
                .last_provider_event
                .as_deref(),
            Some("route_released_after_browser_close")
        );
        assert_eq!(state.route_pool[&pool_entry_id].state, "available");
        assert_eq!(
            state.route_pool[&pool_entry_id].current_route_allocation_id,
            None
        );

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn daemon_teardown_preserves_registered_work_after_unexpected_process_exit() {
        let home = temp_home("service-health-registered-crash-continuity");
        let profile_path = home.join("odollo-profile");
        fs::create_dir_all(&profile_path).unwrap();
        let store = JsonServiceStateStore::new(home.join("state.json"));
        let repository = LockedServiceStateRepository::new(store.clone());
        let session_id = "odollo-fulfillment";
        let browser_id = service_browser_id_for_session(session_id);
        let profile_id = "odollo-fedex";
        let principal_id = "principal:odollo-fulfillment";
        let profile_digest =
            agent_browser_lease_authority::canonical_profile_identity_digest(&profile_path)
                .unwrap();
        let mut state = ServiceState {
            profiles: BTreeMap::from([(
                profile_id.to_string(),
                crate::native::service_model::BrowserProfile {
                    id: profile_id.to_string(),
                    user_data_dir: Some(profile_path.display().to_string()),
                    ..crate::native::service_model::BrowserProfile::default()
                },
            )]),
            sessions: BTreeMap::from([(
                session_id.to_string(),
                BrowserSession {
                    id: session_id.to_string(),
                    profile_id: Some(profile_id.to_string()),
                    browser_ids: vec![browser_id.clone()],
                    lease: LeaseState::Exclusive,
                    ..BrowserSession::default()
                },
            )]),
            browsers: BTreeMap::from([(
                browser_id.clone(),
                BrowserProcess {
                    id: browser_id.clone(),
                    profile_id: Some(profile_id.to_string()),
                    active_session_ids: vec![session_id.to_string()],
                    health: BrowserHealth::Ready,
                    ..BrowserProcess::default()
                },
            )]),
            events: vec![ServiceEvent {
                id: "event-unexpected-exit".to_string(),
                kind: ServiceEventKind::BrowserHealthChanged,
                browser_id: Some(browser_id.clone()),
                details: Some(serde_json::json!({
                    "currentReasonKind": "process_exited",
                    "processExitCause": "unexpected_process_exit",
                })),
                ..ServiceEvent::default()
            }],
            runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistry::from_owner(
                crate::runtime_owner_transfer::ProfileOwner {
                    owner_id: "owner-odollo".to_string(),
                    profile_identity_digest: profile_digest.clone(),
                    state: crate::runtime_owner_transfer::ProfileOwnerState::Ready,
                    owner_generation: 1,
                    browser_id: browser_id.clone(),
                    daemon_session_route: session_id.to_string(),
                    process_instance_digest: "1".repeat(64),
                    browser_family: "chrome".to_string(),
                    cdp_endpoint_identity_digest: "2".repeat(64),
                    target_set_digest: "3".repeat(64),
                    pending_transfer: None,
                    last_transition: None,
                },
            ),
            ..ServiceState::default()
        };
        let capability = "service-health-capability-with-more-than-thirty-two-characters";
        let registered = crate::native::service_principal::register_profile_capability(
            &mut state.service_principals,
            crate::native::service_principal::ServicePrincipalRegistrationRequest {
                principal_id: principal_id.to_string(),
                display_name: None,
                profile_id: profile_id.to_string(),
                registered_at: Some("2026-08-27T17:00:00Z".to_string()),
                registered_by: Some("test".to_string()),
            },
            capability,
        )
        .unwrap();
        state
            .runtime_owner_registry
            .bind_principal_authority(
                crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                    principal_id: principal_id.to_string(),
                    profile_id: profile_id.to_string(),
                    profile_identity_digest: profile_digest,
                    capability_id: registered.capability.capability_id,
                    provenance: crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
                    owner_generation: 1,
                },
            )
            .unwrap();
        let authority = crate::native::service_principal::authenticate_profile_capability(
            &state.service_principals,
            capability,
            Some(profile_id),
        )
        .unwrap();
        crate::native::service_principal::bind_session_work_lease(
            &mut state,
            session_id,
            &authority,
            "2099-08-27T19:00:00Z".to_string(),
        )
        .unwrap();
        store.save(&state).unwrap();

        persist_recovery_closed_browser_health_in_repository(
            &repository,
            session_id,
            Some(&BrowserShutdownOutcome {
                polite_close_attempted: true,
                polite_close_failed: true,
                exact_process_exited: true,
                ..BrowserShutdownOutcome::default()
            }),
        )
        .unwrap();

        let persisted = store.load().unwrap();
        assert_eq!(persisted.sessions[session_id].lease, LeaseState::Exclusive);
        assert_eq!(
            persisted.sessions[session_id].principal_id.as_deref(),
            Some(principal_id)
        );
        assert_eq!(persisted.browsers[&browser_id].health, BrowserHealth::Ready);

        persist_closed_browser_health_in_repository(
            &repository,
            session_id,
            Some(&BrowserShutdownOutcome {
                polite_close_attempted: true,
                polite_close_succeeded: true,
                exact_process_exited: true,
                ..BrowserShutdownOutcome::default()
            }),
        )
        .unwrap();

        let explicitly_closed = store.load().unwrap();
        assert!(!explicitly_closed.sessions.contains_key(session_id));
        assert!(!explicitly_closed.browsers.contains_key(&browser_id));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn launch_recorded_event_copies_browser_session_context() {
        let mut state = ServiceState {
            sessions: BTreeMap::from([(
                "session-1".to_string(),
                BrowserSession {
                    id: "session-1".to_string(),
                    profile_id: Some("work".to_string()),
                    service_name: Some("JournalDownloader".to_string()),
                    agent_name: Some("codex".to_string()),
                    task_name: Some("probeACSwebsite".to_string()),
                    browser_ids: vec!["browser-1".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        };
        let browser = BrowserProcess {
            id: "browser-1".to_string(),
            profile_id: Some("work".to_string()),
            active_session_ids: vec!["session-1".to_string()],
            health: BrowserHealth::Ready,
            ..BrowserProcess::default()
        };

        let metadata = ServiceLaunchMetadata {
            browser_stderr_log_path: Some(
                "/home/user/.agent-browser/tmp/chrome-launches/chrome-123.stderr.log".to_string(),
            ),
            browser_capability_launch: Some(serde_json::json!({
                "applied": false,
                "reason": "profile_compatibility_missing_or_blocked",
                "browserBuild": "chromiumQ"
            })),
            ..ServiceLaunchMetadata::default()
        };
        record_browser_launch_recorded_event(
            &mut state,
            "browser-1",
            None,
            &browser,
            Some(&metadata),
        );

        let event = state.events.first().unwrap();
        assert_eq!(event.kind, ServiceEventKind::BrowserLaunchRecorded);
        assert_eq!(event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(event.profile_id.as_deref(), Some("work"));
        assert_eq!(event.session_id.as_deref(), Some("session-1"));
        assert_eq!(event.service_name.as_deref(), Some("JournalDownloader"));
        assert_eq!(event.agent_name.as_deref(), Some("codex"));
        assert_eq!(event.task_name.as_deref(), Some("probeACSwebsite"));
        assert_eq!(
            event.details.as_ref().unwrap()["browserStderrLogPath"],
            "/home/user/.agent-browser/tmp/chrome-launches/chrome-123.stderr.log"
        );
        assert_eq!(
            event.details.as_ref().unwrap()["browserCapabilityLaunch"]["reason"],
            "profile_compatibility_missing_or_blocked"
        );
    }

    #[test]
    fn recovery_started_event_copies_browser_session_context() {
        let mut state = ServiceState {
            sessions: BTreeMap::from([(
                "session-1".to_string(),
                BrowserSession {
                    id: "session-1".to_string(),
                    profile_id: Some("work".to_string()),
                    service_name: Some("JournalDownloader".to_string()),
                    agent_name: Some("codex".to_string()),
                    task_name: Some("probeACSwebsite".to_string()),
                    browser_ids: vec!["browser-1".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        };
        let browser = BrowserProcess {
            id: "browser-1".to_string(),
            profile_id: Some("work".to_string()),
            active_session_ids: vec!["session-1".to_string()],
            health: BrowserHealth::CdpDisconnected,
            pid: Some(1234),
            cdp_endpoint: Some("ws://127.0.0.1:9222/devtools/browser/old".to_string()),
            ..BrowserProcess::default()
        };

        record_browser_recovery_started_event(
            &mut state,
            "browser-1",
            &browser,
            BrowserRecoveryReasonKind::CdpDisconnected,
            "cdp lost",
            Some(BrowserRecoveryPolicy {
                attempt: 2,
                retry_budget: 3,
                retry_budget_exceeded: false,
                next_retry_delay_ms: 2_000,
                source: BrowserRecoveryPolicySource {
                    retry_budget: BrowserRecoveryPolicyValueSource::Config,
                    base_backoff_ms: BrowserRecoveryPolicyValueSource::Env,
                    max_backoff_ms: BrowserRecoveryPolicyValueSource::Cli,
                },
            }),
        );

        let event = state.events.first().unwrap();
        assert_eq!(event.kind, ServiceEventKind::BrowserRecoveryStarted);
        assert_eq!(event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(event.profile_id.as_deref(), Some("work"));
        assert_eq!(event.session_id.as_deref(), Some("session-1"));
        assert_eq!(event.service_name.as_deref(), Some("JournalDownloader"));
        assert_eq!(event.agent_name.as_deref(), Some("codex"));
        assert_eq!(event.task_name.as_deref(), Some("probeACSwebsite"));
        assert_eq!(event.current_health, Some(BrowserHealth::CdpDisconnected));
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("reasonKind"))
                .and_then(|reason| reason.as_str()),
            Some("cdp_disconnected")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("reason"))
                .and_then(|reason| reason.as_str()),
            Some("cdp lost")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("attempt"))
                .and_then(|attempt| attempt.as_u64()),
            Some(2)
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("retryBudget"))
                .and_then(|budget| budget.as_u64()),
            Some(3)
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("retryBudgetExceeded"))
                .and_then(|exceeded| exceeded.as_bool()),
            Some(false)
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("nextRetryDelayMs"))
                .and_then(|delay| delay.as_u64()),
            Some(2_000)
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("policySource"))
                .and_then(|source| source.get("retryBudget"))
                .and_then(|source| source.as_str()),
            Some("config")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("policySource"))
                .and_then(|source| source.get("baseBackoffMs"))
                .and_then(|source| source.as_str()),
            Some("env")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("policySource"))
                .and_then(|source| source.get("maxBackoffMs"))
                .and_then(|source| source.as_str()),
            Some("cli")
        );
    }

    #[test]
    fn recovery_started_event_marks_unexpected_process_exit_cause() {
        let mut state = ServiceState::default();
        let browser = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            pid: Some(1234),
            ..BrowserProcess::default()
        };

        record_browser_recovery_started_event(
            &mut state,
            "browser-1",
            &browser,
            BrowserRecoveryReasonKind::ProcessExited,
            "browser process exited",
            None,
        );

        let event = state.events.first().unwrap();
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("processExitCause"))
                .and_then(|cause| cause.as_str()),
            Some("unexpected_process_exit")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("failureClass"))
                .and_then(|class| class.as_str()),
            Some("browser_process_exited")
        );
    }

    #[test]
    fn recovery_reason_kind_tracks_browser_health() {
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::ProcessExited),
            BrowserRecoveryReasonKind::ProcessExited
        );
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::CdpDisconnected),
            BrowserRecoveryReasonKind::CdpDisconnected
        );
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::Unreachable),
            BrowserRecoveryReasonKind::UnreachableEndpoint
        );
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::Degraded),
            BrowserRecoveryReasonKind::DegradedTargets
        );
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::Closing),
            BrowserRecoveryReasonKind::OperatorRequestedClose
        );
        assert_eq!(
            recovery_reason_kind_for_health(BrowserHealth::Ready),
            BrowserRecoveryReasonKind::PersistedUnhealthyState
        );
    }

    #[test]
    fn process_exit_cause_tracks_client_facing_exit_vocabulary() {
        assert_eq!(
            process_exit_cause_for_health(BrowserHealth::ProcessExited),
            Some(BrowserProcessExitCause::UnexpectedProcessExit)
        );
        assert_eq!(
            process_exit_cause_for_health(BrowserHealth::Closing),
            Some(BrowserProcessExitCause::OperatorRequestedClose)
        );
        assert_eq!(process_exit_cause_for_health(BrowserHealth::Ready), None);
    }

    #[test]
    fn health_changed_event_includes_structured_reason_kinds() {
        let mut state = ServiceState::default();
        let previous = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            ..BrowserProcess::default()
        };
        let current = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::CdpDisconnected,
            last_error: Some("CDP endpoint is unreachable: ws://old".to_string()),
            ..BrowserProcess::default()
        };

        record_browser_health_changed_event(&mut state, "browser-1", Some(&previous), &current);

        let event = state.events.first().unwrap();
        assert_eq!(event.kind, ServiceEventKind::BrowserHealthChanged);
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("currentReasonKind"))
                .and_then(|reason| reason.as_str()),
            Some("cdp_disconnected")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("failureClass"))
                .and_then(|class| class.as_str()),
            Some("cdp_unresponsive")
        );
        assert!(event
            .details
            .as_ref()
            .and_then(|details| details.get("previousReasonKind"))
            .is_none());
    }

    #[test]
    fn health_changed_event_marks_unexpected_process_exit_cause() {
        let mut state = ServiceState::default();
        let previous = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            ..BrowserProcess::default()
        };
        let current = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            last_error: Some("Recorded browser PID 1234 is no longer running".to_string()),
            ..BrowserProcess::default()
        };

        record_browser_health_changed_event(&mut state, "browser-1", Some(&previous), &current);

        let event = state.events.first().unwrap();
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("processExitCause"))
                .and_then(|cause| cause.as_str()),
            Some("unexpected_process_exit")
        );
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("failureClass"))
                .and_then(|class| class.as_str()),
            Some("browser_process_exited")
        );
    }

    #[test]
    fn health_observation_retains_failure_evidence_on_browser_record() {
        let mut browser = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            last_error: Some("Recorded browser PID 1234 is no longer running".to_string()),
            ..BrowserProcess::default()
        };
        let details = browser_health_observation_details(
            &browser,
            Some(serde_json::json!({
                "processExitDetection": "persisted_pid_probe",
                "processExitPid": 1234,
            })),
        );

        apply_browser_health_observation(&mut browser, Some(&details));

        let observation = browser.last_health_observation.as_ref().unwrap();
        assert_eq!(observation.health, BrowserHealth::ProcessExited);
        assert_eq!(observation.reason_kind.as_deref(), Some("process_exited"));
        assert_eq!(
            observation.failure_class.as_deref(),
            Some("browser_process_exited")
        );
        assert_eq!(
            observation.process_exit_cause.as_deref(),
            Some("unexpected_process_exit")
        );
        assert_eq!(
            observation
                .details
                .as_ref()
                .and_then(|details| details.get("processExitPid"))
                .and_then(|pid| pid.as_u64()),
            Some(1234)
        );
    }

    #[test]
    fn health_observation_clears_when_browser_is_ready() {
        let mut browser = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            last_health_observation: Some(BrowserHealthObservation {
                observed_at: "2026-04-27T00:00:00Z".to_string(),
                health: BrowserHealth::ProcessExited,
                failure_class: Some("browser_process_exited".to_string()),
                ..BrowserHealthObservation::default()
            }),
            ..BrowserProcess::default()
        };
        browser.health = BrowserHealth::Ready;

        apply_browser_health_observation(&mut browser, None);

        assert!(browser.last_health_observation.is_none());
    }

    #[test]
    fn health_changed_event_carries_previous_reason_kind_on_recovery() {
        let mut state = ServiceState::default();
        let previous = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            last_error: Some("Recorded browser PID 1234 is no longer running".to_string()),
            ..BrowserProcess::default()
        };
        let current = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            ..BrowserProcess::default()
        };

        record_browser_health_changed_event(&mut state, "browser-1", Some(&previous), &current);

        let event = state.events.first().unwrap();
        assert_eq!(
            event
                .details
                .as_ref()
                .and_then(|details| details.get("previousReasonKind"))
                .and_then(|reason| reason.as_str()),
            Some("process_exited")
        );
        assert!(event
            .details
            .as_ref()
            .and_then(|details| details.get("currentReasonKind"))
            .is_none());
    }

    async fn serve_json_version(listener: TcpListener) {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf).await;
        let body = r#"{"Browser":"Chrome/123"}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }

    async fn serve_cdp_version_and_list(listener: TcpListener, list_body: &'static str) {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let read = stream.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..read]);
            let body = if request.contains("/json/list") {
                list_body
            } else {
                r#"{"Browser":"Chrome/123"}"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    }

    async fn serve_cdp_version_and_list_with_delayed_version(
        listener: TcpListener,
        list_body: &'static str,
        version_requested_tx: oneshot::Sender<()>,
        version_release_rx: oneshot::Receiver<()>,
    ) {
        let mut version_requested_tx = Some(version_requested_tx);
        let mut version_release_rx = Some(version_release_rx);

        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let read = stream.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..read]);
            let body = if request.contains("/json/list") {
                list_body
            } else {
                if let Some(tx) = version_requested_tx.take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = version_release_rx.take() {
                    let _ = rx.await;
                }
                r#"{"Browser":"Chrome/123"}"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    }

    #[test]
    fn cdp_version_url_normalizes_websocket_endpoint() {
        assert_eq!(
            cdp_version_url("ws://127.0.0.1:9222/devtools/browser/abc?token=1").as_deref(),
            Some("http://127.0.0.1:9222/json/version")
        );
        assert_eq!(
            cdp_version_url("https://example.com/devtools/browser/abc").as_deref(),
            Some("https://example.com/json/version")
        );
        assert!(cdp_version_url("file:///tmp/not-cdp").is_none());
    }

    #[test]
    fn cdp_list_url_normalizes_websocket_endpoint() {
        assert_eq!(
            cdp_list_url("ws://127.0.0.1:9222/devtools/browser/abc?token=1").as_deref(),
            Some("http://127.0.0.1:9222/json/list")
        );
    }

    #[tokio::test]
    async fn refresh_marks_reachable_cdp_ready() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_json_version(listener));
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Unreachable,
            cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
            last_error: Some("previous failure".to_string()),
            ..BrowserProcess::default()
        });

        refresh_persisted_browser_health(&mut state).await;
        server.await.unwrap();

        let browser = &state.browsers["browser-1"];
        assert_eq!(browser.health, BrowserHealth::Ready);
        assert_eq!(browser.last_error, None);
    }

    #[tokio::test]
    async fn reconcile_discovers_live_cdp_targets() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_cdp_version_and_list(
            listener,
            r#"[
                {"id":"page-1","type":"page","title":"Example","url":"https://example.com"},
                {"id":"devtools-1","type":"page","title":"DevTools","url":"devtools://devtools/bundled/inspector.html"}
            ]"#,
        ));
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
            active_session_ids: vec!["session-1".to_string()],
            ..BrowserProcess::default()
        });
        state.tabs.insert(
            "target:stale".to_string(),
            BrowserTab {
                id: "target:stale".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("stale".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-1".to_string()),
                ..BrowserTab::default()
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:stale".to_string()],
                ..BrowserSession::default()
            },
        );

        reconcile_service_state(&mut state).await;
        server.await.unwrap();

        let tab = &state.tabs["target:page-1"];
        assert_eq!(tab.browser_id, "browser-1");
        assert_eq!(tab.target_id.as_deref(), Some("page-1"));
        assert_eq!(tab.lifecycle, TabLifecycle::Ready);
        assert_eq!(tab.url.as_deref(), Some("https://example.com"));
        assert_eq!(tab.title.as_deref(), Some("Example"));
        assert_eq!(tab.owner_session_id.as_deref(), Some("session-1"));
        assert!(!state.tabs.contains_key("target:devtools-1"));

        let session = &state.sessions["session-1"];
        assert_eq!(session.browser_ids, vec!["browser-1"]);
        assert_eq!(session.tab_ids, vec!["target:page-1"]);
        assert_eq!(state.tabs["target:stale"].lifecycle, TabLifecycle::Closed);
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["changedTabs"],
            2
        );
        let tab_event = state
            .events
            .iter()
            .find(|event| event.kind == ServiceEventKind::TabLifecycleChanged)
            .unwrap();
        assert_eq!(tab_event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(
            tab_event.details.as_ref().unwrap()["tabId"],
            "target:page-1"
        );
        assert_eq!(
            tab_event.details.as_ref().unwrap()["currentLifecycle"],
            "ready"
        );
    }

    #[test]
    fn reconcile_reassigns_tab_relationships_when_owner_session_changes() {
        let browser = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            active_session_ids: vec!["session-new".to_string()],
            ..BrowserProcess::default()
        };
        let mut state = service_state_with_browser(browser.clone());
        state.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("page-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-old".to_string()),
                ..BrowserTab::default()
            },
        );
        state.sessions.insert(
            "session-old".to_string(),
            BrowserSession {
                id: "session-old".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:page-1".to_string()],
                ..BrowserSession::default()
            },
        );

        reconcile_browser_targets(
            &mut state,
            "browser-1",
            &browser,
            vec![CdpHttpTargetInfo {
                id: "page-1".to_string(),
                target_type: "page".to_string(),
                title: "Example".to_string(),
                url: "https://example.com".to_string(),
            }],
        );

        assert!(state.sessions["session-old"].tab_ids.is_empty());
        assert_eq!(
            state.sessions["session-new"].tab_ids,
            vec!["target:page-1".to_string()]
        );
        assert_eq!(
            state.tabs["target:page-1"].owner_session_id.as_deref(),
            Some("session-new")
        );
        let repair_event = state
            .events
            .iter()
            .find(|event| {
                event.kind == ServiceEventKind::Reconciliation
                    && event.details.as_ref().is_some_and(|details| {
                        details["action"] == "session_tab_ownership_repaired"
                    })
            })
            .unwrap();
        assert_eq!(repair_event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(
            repair_event.details.as_ref().unwrap()["ownerSessionId"],
            "session-new"
        );
        assert_eq!(
            repair_event.details.as_ref().unwrap()["removedRelationshipCount"],
            1
        );
        assert_eq!(
            repair_event.details.as_ref().unwrap()["removedRelations"][0]["sessionId"],
            "session-old"
        );
        assert_eq!(
            repair_event.details.as_ref().unwrap()["removedRelations"][0]["tabId"],
            "target:page-1"
        );
    }

    #[test]
    fn reconcile_removes_session_tab_relationships_without_owner_session() {
        let browser = BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            active_session_ids: Vec::new(),
            ..BrowserProcess::default()
        };
        let mut state = service_state_with_browser(browser.clone());
        state.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("page-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-old".to_string()),
                ..BrowserTab::default()
            },
        );
        state.sessions.insert(
            "session-old".to_string(),
            BrowserSession {
                id: "session-old".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:page-1".to_string()],
                ..BrowserSession::default()
            },
        );

        reconcile_browser_targets(
            &mut state,
            "browser-1",
            &browser,
            vec![CdpHttpTargetInfo {
                id: "page-1".to_string(),
                target_type: "page".to_string(),
                title: "Example".to_string(),
                url: "https://example.com".to_string(),
            }],
        );

        assert!(state.sessions["session-old"].tab_ids.is_empty());
        assert!(!state.sessions.contains_key(""));
        assert_eq!(state.tabs["target:page-1"].owner_session_id, None);
        let repair_event = state
            .events
            .iter()
            .find(|event| {
                event.kind == ServiceEventKind::Reconciliation
                    && event.details.as_ref().is_some_and(|details| {
                        details["action"] == "session_tab_ownership_repaired"
                    })
            })
            .unwrap();
        assert_eq!(repair_event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(
            repair_event.details.as_ref().unwrap()["ownerSessionId"],
            serde_json::Value::Null
        );
        assert_eq!(
            repair_event.details.as_ref().unwrap()["removedRelationshipCount"],
            1
        );
    }

    #[tokio::test]
    async fn reconcile_marks_target_list_failure_degraded() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_cdp_version_and_list(listener, r#"not-json"#));
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
            ..BrowserProcess::default()
        });
        state.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("page-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-1".to_string()),
                ..BrowserTab::default()
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:page-1".to_string()],
                ..BrowserSession::default()
            },
        );

        reconcile_service_state(&mut state).await;
        server.await.unwrap();

        let browser = &state.browsers["browser-1"];
        assert_eq!(browser.health, BrowserHealth::Degraded);
        assert!(browser
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("Failed to parse CDP targets"));
        assert_eq!(
            state
                .events
                .iter()
                .find(|event| event.kind == ServiceEventKind::BrowserHealthChanged)
                .unwrap()
                .current_health,
            Some(BrowserHealth::Degraded)
        );
        assert_eq!(
            state
                .reconciliation
                .as_ref()
                .map(|snapshot| snapshot.changed_browsers),
            Some(1)
        );
        assert_eq!(state.tabs["target:page-1"].lifecycle, TabLifecycle::Closed);
        assert!(state.sessions["session-1"].tab_ids.is_empty());
    }

    #[tokio::test]
    async fn reconcile_closes_tabs_for_non_ready_browser() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::ProcessExited,
            ..BrowserProcess::default()
        });
        state.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("page-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-1".to_string()),
                ..BrowserTab::default()
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:page-1".to_string()],
                ..BrowserSession::default()
            },
        );

        reconcile_service_state(&mut state).await;

        assert!(!state.browsers.contains_key("browser-1"));
        assert!(!state.tabs.contains_key("target:page-1"));
        assert!(!state.sessions.contains_key("session-1"));
        let tab_event = state
            .events
            .iter()
            .find(|event| event.kind == ServiceEventKind::TabLifecycleChanged)
            .unwrap();
        assert_eq!(
            tab_event.details.as_ref().unwrap()["currentLifecycle"],
            "closed"
        );
    }

    #[tokio::test]
    async fn reconcile_marks_missing_live_targets_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_cdp_version_and_list(listener, r#"[]"#));
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
            ..BrowserProcess::default()
        });
        state.tabs.insert(
            "target:stale".to_string(),
            BrowserTab {
                id: "target:stale".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("stale".to_string()),
                lifecycle: TabLifecycle::Ready,
                ..BrowserTab::default()
            },
        );

        reconcile_service_state(&mut state).await;
        server.await.unwrap();

        assert_eq!(state.tabs["target:stale"].lifecycle, TabLifecycle::Closed);
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["changedTabs"],
            1
        );
        let tab_event = state
            .events
            .iter()
            .find(|event| event.kind == ServiceEventKind::TabLifecycleChanged)
            .unwrap();
        assert_eq!(tab_event.details.as_ref().unwrap()["tabId"], "target:stale");
        assert_eq!(
            tab_event.details.as_ref().unwrap()["previousLifecycle"],
            "ready"
        );
        assert_eq!(
            tab_event.details.as_ref().unwrap()["currentLifecycle"],
            "closed"
        );
    }

    #[test]
    fn reconcile_merges_duplicate_ready_browsers_with_same_cdp_endpoint() {
        let mut state = ServiceState::default();
        state.browsers.insert(
            "session:odollo-carrier-ups".to_string(),
            BrowserProcess {
                id: "session:odollo-carrier-ups".to_string(),
                profile_id: Some("stealthcdp-default".to_string()),
                health: BrowserHealth::Ready,
                cdp_endpoint: Some("ws://127.0.0.1:37173/devtools/browser/shared".to_string()),
                active_session_ids: vec!["odollo-carrier-ups".to_string()],
                display_allocation_id: Some(
                    "display:private_virtual_display:session-odollo-carrier-ups".to_string(),
                ),
                ..BrowserProcess::default()
            },
        );
        state.browsers.insert(
            "session:odollo-carrier-usps".to_string(),
            BrowserProcess {
                id: "session:odollo-carrier-usps".to_string(),
                profile_id: Some("stealthcdp-default".to_string()),
                health: BrowserHealth::Ready,
                pid: Some(14983),
                display_name: Some(":115".to_string()),
                cdp_endpoint: Some("ws://127.0.0.1:37173/devtools/browser/shared".to_string()),
                active_session_ids: vec!["odollo-carrier-usps".to_string()],
                display_allocation_id: Some(
                    "display:private_virtual_display:session-odollo-carrier-usps".to_string(),
                ),
                ..BrowserProcess::default()
            },
        );
        for (session_id, browser_id, tab_ids, conflicts) in [
            (
                "odollo-carrier-ups",
                "session:odollo-carrier-ups",
                Vec::<String>::new(),
                vec!["odollo-carrier-usps".to_string()],
            ),
            (
                "odollo-carrier-usps",
                "session:odollo-carrier-usps",
                vec!["target:usps".to_string()],
                vec!["odollo-carrier-ups".to_string()],
            ),
        ] {
            state.sessions.insert(
                session_id.to_string(),
                BrowserSession {
                    id: session_id.to_string(),
                    profile_id: Some("stealthcdp-default".to_string()),
                    lease: LeaseState::Exclusive,
                    browser_ids: vec![browser_id.to_string()],
                    tab_ids,
                    profile_lease_conflict_session_ids: conflicts,
                    ..BrowserSession::default()
                },
            );
        }
        state.tabs.insert(
            "target:usps".to_string(),
            BrowserTab {
                id: "target:usps".to_string(),
                browser_id: "session:odollo-carrier-usps".to_string(),
                lifecycle: TabLifecycle::Ready,
                ..BrowserTab::default()
            },
        );

        assert_eq!(merge_duplicate_live_browser_records(&mut state), 1);

        assert!(!state.browsers.contains_key("session:odollo-carrier-ups"));
        let canonical = &state.browsers["session:odollo-carrier-usps"];
        assert_eq!(canonical.pid, Some(14983));
        assert_eq!(
            canonical.active_session_ids,
            vec!["odollo-carrier-usps", "odollo-carrier-ups"]
        );
        assert_eq!(
            state.sessions["odollo-carrier-ups"].browser_ids,
            vec!["session:odollo-carrier-usps"]
        );
        assert_eq!(
            state.sessions["odollo-carrier-usps"].browser_ids,
            vec!["session:odollo-carrier-usps"]
        );
        assert!(state.sessions["odollo-carrier-ups"]
            .profile_lease_conflict_session_ids
            .is_empty());
        assert!(state.sessions["odollo-carrier-usps"]
            .profile_lease_conflict_session_ids
            .is_empty());
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["action"],
            "duplicate_browser_record_merged"
        );
    }

    #[tokio::test]
    async fn reconcile_records_tab_metadata_change_events() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_cdp_version_and_list(
            listener,
            r#"[
                {"id":"page-1","type":"page","title":"New Title","url":"https://example.com/new"}
            ]"#,
        ));
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some(format!("ws://127.0.0.1:{}/devtools/browser/abc", port)),
            ..BrowserProcess::default()
        });
        state.tabs.insert(
            "target:page-1".to_string(),
            BrowserTab {
                id: "target:page-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("page-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                url: Some("https://example.com/old".to_string()),
                title: Some("Old Title".to_string()),
                ..BrowserTab::default()
            },
        );

        reconcile_service_state(&mut state).await;
        server.await.unwrap();

        let tab_event = state
            .events
            .iter()
            .find(|event| event.kind == ServiceEventKind::TabLifecycleChanged)
            .unwrap();
        assert_eq!(tab_event.message, "Tab target:page-1 metadata changed");
        assert_eq!(
            tab_event.details.as_ref().unwrap()["previousUrl"],
            "https://example.com/old"
        );
        assert_eq!(
            tab_event.details.as_ref().unwrap()["currentUrl"],
            "https://example.com/new"
        );
        assert_eq!(
            tab_event.details.as_ref().unwrap()["previousTitle"],
            "Old Title"
        );
        assert_eq!(
            tab_event.details.as_ref().unwrap()["currentTitle"],
            "New Title"
        );
    }

    #[tokio::test]
    async fn reconcile_records_summary_snapshot() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/abc".to_string()),
            ..BrowserProcess::default()
        });

        use crate::native::service_model::{
            ProfileSeedingHandoffRecord, ProfileSeedingHandoffState,
        };
        state.profile_seeding_handoffs.insert(
            "fixture:example".to_string(),
            ProfileSeedingHandoffRecord {
                id: "fixture:example".to_string(),
                profile_id: "fixture".to_string(),
                target_service_id: "example".to_string(),
                pid: Some(u32::MAX),
                state: ProfileSeedingHandoffState::SeedingWaitingForClose,
                ..ProfileSeedingHandoffRecord::default()
            },
        );
        let summary = reconcile_service_state(&mut state).await;
        assert_eq!(
            state.profile_seeding_handoffs["fixture:example"].state,
            ProfileSeedingHandoffState::SeedingClosedUnverified
        );
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["closedSeedingHandoffCount"],
            1
        );

        assert_eq!(summary.browser_count, 0);
        assert_eq!(summary.changed_browsers, 1);
        let reconciliation = state.reconciliation.as_ref().unwrap();
        assert_eq!(reconciliation.browser_count, 0);
        assert_eq!(reconciliation.changed_browsers, 1);
        assert!(reconciliation.last_reconciled_at.is_some());
        assert_eq!(reconciliation.last_error, None);
        assert_eq!(state.events.len(), 2);
        assert_eq!(state.events[0].kind, ServiceEventKind::BrowserHealthChanged);
        assert_eq!(state.events[0].browser_id.as_deref(), Some("browser-1"));
        assert_eq!(state.events[0].previous_health, Some(BrowserHealth::Ready));
        assert_eq!(
            state.events[0].current_health,
            Some(BrowserHealth::Unreachable)
        );
        assert!(!state.browsers.contains_key("browser-1"));
        assert_eq!(state.events[1].kind, ServiceEventKind::Reconciliation);
    }

    #[tokio::test]
    async fn reconcile_expires_stale_session_leases_with_response_evidence() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Launching,
            active_session_ids: vec!["expired-session".to_string(), "fresh-session".to_string()],
            ..BrowserProcess::default()
        });
        state.sessions.insert(
            "expired-session".to_string(),
            BrowserSession {
                id: "expired-session".to_string(),
                lease: LeaseState::Shared,
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["tab-expired".to_string()],
                expires_at: Some("2026-01-01T00:00:00Z".to_string()),
                ..BrowserSession::default()
            },
        );
        state.sessions.insert(
            "fresh-session".to_string(),
            BrowserSession {
                id: "fresh-session".to_string(),
                lease: LeaseState::Shared,
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["tab-fresh".to_string()],
                expires_at: Some("2999-01-01T00:00:00Z".to_string()),
                ..BrowserSession::default()
            },
        );
        state.tabs.insert(
            "tab-expired".to_string(),
            BrowserTab {
                id: "tab-expired".to_string(),
                browser_id: "browser-1".to_string(),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("expired-session".to_string()),
                ..BrowserTab::default()
            },
        );
        state.tabs.insert(
            "tab-fresh".to_string(),
            BrowserTab {
                id: "tab-fresh".to_string(),
                browser_id: "browser-1".to_string(),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("fresh-session".to_string()),
                ..BrowserTab::default()
            },
        );

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(
            summary.expired_session_leases,
            vec!["expired-session".to_string()]
        );
        assert_eq!(state.sessions["expired-session"].lease, LeaseState::Expired);
        assert_eq!(state.sessions["fresh-session"].lease, LeaseState::Shared);
        assert!(state.browsers.contains_key("browser-1"));
        assert_eq!(
            state.browsers["browser-1"].active_session_ids,
            vec!["fresh-session".to_string()]
        );
        assert!(state.tabs.contains_key("tab-expired"));
        let reconciliation = state.events.last().unwrap();
        assert_eq!(reconciliation.kind, ServiceEventKind::Reconciliation);
        assert_eq!(
            reconciliation.details.as_ref().unwrap()["expiredSessionLeases"],
            serde_json::json!(["expired-session"])
        );
        assert_eq!(
            reconciliation.details.as_ref().unwrap()["expiredSessionLeaseCount"],
            1
        );
    }

    #[tokio::test]
    async fn reconcile_removes_process_exited_browser_operational_state_after_event() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            pid: Some(i32::MAX as u32),
            cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/abc".to_string()),
            active_session_ids: vec!["session-1".to_string()],
            ..BrowserProcess::default()
        });
        state.browser_process_identities.insert(
            "browser-1".to_string(),
            ServiceBrowserProcessIdentity {
                process_identity: crate::process_identity::RecordedProcessIdentity {
                    pid: i32::MAX as u32,
                    start_token: "missing-process".to_string(),
                    executable_path: Some("/opt/chrome".to_string()),
                    browser_family: Some("chrome".to_string()),
                },
                user_data_dir: Some("/tmp/default-service-profile".to_string()),
                runtime_profile: None,
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                browser_ids: vec!["browser-1".to_string()],
                tab_ids: vec!["target:old".to_string()],
                ..BrowserSession::default()
            },
        );
        state.tabs.insert(
            "target:old".to_string(),
            BrowserTab {
                id: "target:old".to_string(),
                browser_id: "browser-1".to_string(),
                session_id: Some("session-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                ..BrowserTab::default()
            },
        );

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(summary.browser_count, 0);
        assert_eq!(summary.changed_browsers, 1);
        assert!(!state.browsers.contains_key("browser-1"));
        assert!(!state.browser_process_identities.contains_key("browser-1"));
        assert!(!state.sessions.contains_key("session-1"));
        assert!(!state.tabs.contains_key("target:old"));
        let health_event = state
            .events
            .iter()
            .find(|event| event.kind == ServiceEventKind::BrowserHealthChanged)
            .unwrap();
        assert_eq!(health_event.browser_id.as_deref(), Some("browser-1"));
        assert_eq!(health_event.previous_health, Some(BrowserHealth::Ready));
        assert_eq!(
            health_event.current_health,
            Some(BrowserHealth::ProcessExited)
        );
        let reconciliation = state.events.last().unwrap();
        assert_eq!(reconciliation.kind, ServiceEventKind::Reconciliation);
        assert_eq!(
            reconciliation.details.as_ref().unwrap()["removedTerminatedBrowsers"],
            1
        );
    }

    #[tokio::test]
    async fn reconcile_removes_proven_terminal_degraded_placeholder() {
        use crate::runtime_owner_transfer::{
            CleanupObligationState, ProfileOwner, ProfileOwnerState, RuntimeLaneLifecycleState,
            RuntimeLifecycleRecord, RuntimeOwnerRegistry,
        };
        let browser_id = "session:terminal-viewer";
        let profile_digest = "a".repeat(64);
        let mut state = service_state_with_browser(BrowserProcess {
            id: browser_id.to_string(),
            health: BrowserHealth::Degraded,
            active_session_ids: vec!["terminal-viewer".to_string()],
            last_error: Some("Late polite close failed after process cleanup".to_string()),
            ..BrowserProcess::default()
        });
        state.runtime_owner_registry = RuntimeOwnerRegistry::from_owner(ProfileOwner {
            owner_id: "terminal-owner".to_string(),
            profile_identity_digest: profile_digest.clone(),
            state: ProfileOwnerState::Ready,
            owner_generation: 3,
            browser_id: browser_id.to_string(),
            daemon_session_route: "terminal-viewer".to_string(),
            process_instance_digest: "1".repeat(64),
            browser_family: "chrome".to_string(),
            cdp_endpoint_identity_digest: "2".repeat(64),
            target_set_digest: "3".repeat(64),
            pending_transfer: None,
            last_transition: None,
        });
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .lifecycle_rows
            .insert(
                browser_id.to_string(),
                RuntimeLifecycleRecord {
                    logical_browser_id: browser_id.to_string(),
                    profile_identity_digest: profile_digest,
                    owner_generation: 3,
                    lifecycle_state: RuntimeLaneLifecycleState::Terminal,
                    cleanup_obligation_state: CleanupObligationState::Satisfied,
                    terminal_evidence: vec![
                        "exact_process_exited".to_string(),
                        "profile_lock_released".to_string(),
                    ],
                    ..RuntimeLifecycleRecord::default()
                },
            );
        for case in [
            "missing_exit",
            "missing_lock",
            "cleanup_owned",
            "generation_drift",
            "profile_present",
            "session_present",
        ] {
            let mut uncertain = state.clone();
            let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
                &mut uncertain.runtime_owner_registry,
            );
            let lifecycle = registry_fixture.lifecycle_rows.get_mut(browser_id).unwrap();
            match case {
                "missing_exit" => lifecycle
                    .terminal_evidence
                    .retain(|entry| entry != "exact_process_exited"),
                "missing_lock" => lifecycle
                    .terminal_evidence
                    .retain(|entry| entry != "profile_lock_released"),
                "cleanup_owned" => {
                    lifecycle.cleanup_obligation_state = CleanupObligationState::Owned
                }
                "generation_drift" => lifecycle.owner_generation += 1,
                "profile_present" => {
                    uncertain.browsers.get_mut(browser_id).unwrap().profile_id =
                        Some("work".to_string())
                }
                "session_present" => {
                    uncertain.sessions.insert(
                        "terminal-viewer".to_string(),
                        BrowserSession {
                            id: "terminal-viewer".to_string(),
                            browser_ids: vec![browser_id.to_string()],
                            ..BrowserSession::default()
                        },
                    );
                }
                _ => unreachable!(),
            }
            drop(registry_fixture);
            reconcile_service_state(&mut uncertain).await;
            assert!(uncertain.browsers.contains_key(browser_id), "{case}");
        }
        let before = state.runtime_owner_registry.clone();
        let summary = reconcile_service_state(&mut state).await;
        assert_eq!(summary.browser_count, 0);
        assert!(state.browsers.is_empty());
        assert_eq!(state.runtime_owner_registry, before);
        assert!(state
            .events
            .iter()
            .any(|event| event.details.as_ref().is_some_and(|details| {
                details["action"] == "terminal_degraded_placeholder_removed"
                    && details["lastError"] == "Late polite close failed after process cleanup"
            })));
    }

    #[tokio::test]
    async fn reconcile_removes_empty_historical_browser_placeholders() {
        let mut state = ServiceState {
            browsers: BTreeMap::from([
                (
                    "session:missing-session".to_string(),
                    BrowserProcess {
                        id: "session:missing-session".to_string(),
                        health: BrowserHealth::NotStarted,
                        active_session_ids: vec!["missing-session".to_string()],
                        profile_id: Some("default".to_string()),
                        ..BrowserProcess::default()
                    },
                ),
                (
                    "session:released-faulted".to_string(),
                    BrowserProcess {
                        id: "session:released-faulted".to_string(),
                        health: BrowserHealth::Faulted,
                        active_session_ids: vec!["released-faulted".to_string()],
                        view_streams: vec![ViewStream {
                            id: "stale-stream".to_string(),
                            ..ViewStream::default()
                        }],
                        ..BrowserProcess::default()
                    },
                ),
            ]),
            sessions: BTreeMap::from([(
                "released-faulted".to_string(),
                BrowserSession {
                    id: "released-faulted".to_string(),
                    lease: LeaseState::Released,
                    browser_ids: vec!["session:released-faulted".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        };

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(summary.browser_count, 0);
        assert_eq!(summary.changed_browsers, 2);
        assert!(state.browsers.is_empty());
        assert!(state.sessions.is_empty());
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["removedTerminatedBrowsers"],
            2
        );
    }

    #[tokio::test]
    async fn reconcile_removes_released_ready_browser_without_runtime_evidence() {
        let mut state = ServiceState {
            browsers: BTreeMap::from([(
                "session:released-ready".to_string(),
                BrowserProcess {
                    id: "session:released-ready".to_string(),
                    health: BrowserHealth::Ready,
                    active_session_ids: vec!["released-ready".to_string()],
                    profile_id: Some("default".to_string()),
                    view_streams: vec![ViewStream {
                        id: "stale-stream".to_string(),
                        readiness: Some(serde_json::json!({
                            "state": "unavailable",
                            "reason": "missing_cdp_endpoint",
                        })),
                        ..ViewStream::default()
                    }],
                    ..BrowserProcess::default()
                },
            )]),
            sessions: BTreeMap::from([(
                "released-ready".to_string(),
                BrowserSession {
                    id: "released-ready".to_string(),
                    lease: LeaseState::Released,
                    profile_id: Some("default".to_string()),
                    browser_ids: vec!["session:released-ready".to_string()],
                    ..BrowserSession::default()
                },
            )]),
            ..ServiceState::default()
        };

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(summary.browser_count, 0);
        assert_eq!(summary.changed_browsers, 1);
        assert!(state.browsers.is_empty());
        assert!(state.sessions.is_empty());
        assert_eq!(
            state.events.last().unwrap().details.as_ref().unwrap()["removedTerminatedBrowsers"],
            1
        );
    }

    #[tokio::test]
    async fn reconcile_preserves_ready_browser_with_ready_view_stream() {
        let mut state = ServiceState {
            browsers: BTreeMap::from([(
                "browser-rdp".to_string(),
                BrowserProcess {
                    id: "browser-rdp".to_string(),
                    health: BrowserHealth::Ready,
                    view_streams: vec![ViewStream {
                        id: "rdp-stream".to_string(),
                        readiness: Some(serde_json::json!({ "state": "ready" })),
                        ..ViewStream::default()
                    }],
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        };

        let summary = reconcile_service_state(&mut state).await;

        assert_eq!(summary.browser_count, 1);
        assert_eq!(summary.changed_browsers, 0);
        assert_eq!(state.browsers["browser-rdp"].health, BrowserHealth::Ready);
    }

    #[tokio::test]
    async fn reconcile_event_log_is_bounded() {
        let mut state = ServiceState {
            events: (0..MAX_SERVICE_EVENTS)
                .map(|i| ServiceEvent {
                    id: format!("old-{i}"),
                    timestamp: "2026-04-22T00:00:00Z".to_string(),
                    kind: ServiceEventKind::Reconciliation,
                    message: "old".to_string(),
                    ..ServiceEvent::default()
                })
                .collect(),
            browsers: BTreeMap::from([(
                "browser-1".to_string(),
                BrowserProcess {
                    id: "browser-1".to_string(),
                    health: BrowserHealth::NotStarted,
                    ..BrowserProcess::default()
                },
            )]),
            ..ServiceState::default()
        };

        reconcile_service_state(&mut state).await;

        assert_eq!(state.events.len(), MAX_SERVICE_EVENTS);
        assert_ne!(state.events[0].id, "old-0");
        assert_eq!(
            state.events.last().map(|event| event.kind),
            Some(ServiceEventKind::Reconciliation)
        );
    }

    #[tokio::test]
    async fn refresh_marks_unreachable_cdp_without_pid_unreachable() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/abc".to_string()),
            ..BrowserProcess::default()
        });

        refresh_persisted_browser_health(&mut state).await;

        let browser = &state.browsers["browser-1"];
        assert_eq!(browser.health, BrowserHealth::Unreachable);
        assert!(browser
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("CDP endpoint is unreachable"));
    }

    #[tokio::test]
    async fn refresh_marks_dead_pid_process_exited() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-1".to_string(),
            health: BrowserHealth::Ready,
            pid: Some(i32::MAX as u32),
            cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/abc".to_string()),
            ..BrowserProcess::default()
        });
        state.browser_process_identities.insert(
            "browser-1".to_string(),
            ServiceBrowserProcessIdentity {
                process_identity: crate::process_identity::RecordedProcessIdentity {
                    pid: i32::MAX as u32,
                    start_token: "missing-process".to_string(),
                    executable_path: Some("/opt/chrome".to_string()),
                    browser_family: Some("chrome".to_string()),
                },
                user_data_dir: Some("/tmp/default-service-profile".to_string()),
                runtime_profile: None,
            },
        );

        refresh_persisted_browser_health(&mut state).await;

        let browser = &state.browsers["browser-1"];
        assert_eq!(browser.health, BrowserHealth::ProcessExited);
        assert!(browser
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("no longer running"));
    }

    #[tokio::test]
    async fn refresh_rejects_live_unrelated_reused_pid_as_browser_owner() {
        let mut state = service_state_with_browser(BrowserProcess {
            id: "browser-reused-pid".to_string(),
            profile_id: Some("custom:service-profile".to_string()),
            health: BrowserHealth::Ready,
            pid: Some(std::process::id()),
            cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/stale".to_string()),
            ..BrowserProcess::default()
        });
        state.browser_process_identities.insert(
            "browser-reused-pid".to_string(),
            ServiceBrowserProcessIdentity {
                process_identity: crate::process_identity::RecordedProcessIdentity {
                    pid: std::process::id(),
                    start_token: "recorded-browser-instance".to_string(),
                    executable_path: Some("/opt/chrome".to_string()),
                    browser_family: Some("chrome".to_string()),
                },
                user_data_dir: Some("/tmp/custom-service-profile".to_string()),
                runtime_profile: None,
            },
        );

        refresh_persisted_browser_health(&mut state).await;

        let browser = &state.browsers["browser-reused-pid"];
        assert_eq!(browser.health, BrowserHealth::ProcessExited);
        assert!(browser
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("different live process"));
        assert_eq!(
            browser
                .last_health_observation
                .as_ref()
                .and_then(|observation| observation.failure_class.as_deref()),
            Some("browser_process_identity_mismatch")
        );
        assert!(crate::process_identity::process_exists(std::process::id()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refresh_restores_exact_cdp_free_browser_after_ambiguous_identity_observation() {
        let root = std::env::temp_dir().join(format!(
            "service-cdp-free-identity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_micros()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let executable = root.join("service-chrome");
        std::fs::copy("/bin/sleep", &executable).unwrap();
        let mut child = std::process::Command::new(&executable)
            .arg("30")
            .spawn()
            .unwrap();
        let process_identity = crate::process_identity::capture_process_identity(
            child.id(),
            Some(&executable),
            Some("chrome"),
        )
        .unwrap();
        let mut browser = BrowserProcess {
            id: "browser-cdp-free".to_string(),
            health: BrowserHealth::Degraded,
            pid: Some(child.id()),
            last_error: Some(format!(
                "Recorded browser PID {} is live but process ownership is ambiguous",
                child.id()
            )),
            ..BrowserProcess::default()
        };
        apply_browser_health_observation(
            &mut browser,
            Some(&serde_json::json!({
                "failureClass": "browser_process_identity_ambiguous",
            })),
        );
        let mut state = service_state_with_browser(browser);
        state.browser_process_identities.insert(
            "browser-cdp-free".to_string(),
            ServiceBrowserProcessIdentity {
                process_identity,
                user_data_dir: Some(root.join("profile").to_string_lossy().into_owned()),
                runtime_profile: Some("cdp-free".to_string()),
            },
        );

        refresh_persisted_browser_health(&mut state).await;

        let browser = &state.browsers["browser-cdp-free"];
        assert_eq!(browser.health, BrowserHealth::Ready);
        assert_eq!(browser.last_error, None);
        assert_eq!(browser.last_health_observation, None);

        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refresh_accepts_live_default_named_and_custom_service_browsers() {
        let root = std::env::temp_dir().join(format!(
            "service-browser-identity-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_micros()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let executable = root.join("service-chrome");
        std::fs::copy("/bin/sleep", &executable).unwrap();
        let mut child = std::process::Command::new(&executable)
            .arg("30")
            .spawn()
            .unwrap();
        let process_identity = crate::process_identity::capture_process_identity(
            child.id(),
            Some(&executable),
            Some("chrome"),
        )
        .unwrap();
        let mut state = ServiceState::default();
        for (browser_id, profile_id, user_data_dir) in [
            ("browser-default", Some("default"), root.join("default")),
            ("browser-named", Some("work"), root.join("named")),
            (
                "browser-custom-profile",
                Some("custom:service-profile"),
                root.join("custom-path"),
            ),
        ] {
            state.browsers.insert(
                browser_id.to_string(),
                BrowserProcess {
                    id: browser_id.to_string(),
                    profile_id: profile_id.map(str::to_string),
                    health: BrowserHealth::Ready,
                    pid: Some(child.id()),
                    cdp_endpoint: Some("ws://127.0.0.1:9/devtools/browser/stale".to_string()),
                    ..BrowserProcess::default()
                },
            );
            state.browser_process_identities.insert(
                browser_id.to_string(),
                ServiceBrowserProcessIdentity {
                    process_identity: process_identity.clone(),
                    user_data_dir: Some(user_data_dir.to_string_lossy().into_owned()),
                    runtime_profile: None,
                },
            );
        }

        refresh_persisted_browser_health(&mut state).await;

        for browser_id in ["browser-default", "browser-named", "browser-custom-profile"] {
            let browser = &state.browsers[browser_id];
            assert_eq!(browser.health, BrowserHealth::CdpDisconnected);
            assert_ne!(browser.health, BrowserHealth::Degraded);
        }

        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(root);
    }
}
#[allow(dead_code, unused_imports)]
pub(crate) mod service_commands {
    use crate::native::action_runtime::runtime::{
        handle_close, is_stale_page_session_error, optional_command_string,
        recover_browser_command_channel, relaunch_and_restore_page, service_browser_id,
        validate_service_tab_handle_for_current_session,
        validate_service_tab_handle_route_for_current_session, DaemonState, FetchPausedRequest,
        HarEntry, MouseState, RouteEntry, RouteResponse, TrackedRequest,
        AUTH_LOGIN_PREFERRED_SELECTOR_WINDOW_MS, AUTH_LOGIN_SELECTOR_POLL_INTERVAL_MS,
        AUTH_LOGIN_WAIT_UNTIL,
    };
    use crate::native::browser::{
        should_track_target, BrowserManager, BrowserShutdownOutcome, PageInfo,
        ProcessExitObservation, WaitUntil,
    };
    use crate::native::providers;
    use crate::native::remote_view::{
        display_allocation_id_for_route_pool_entry, normalize_remote_view_open_intent,
        plan_remote_view_acquisition, readiness_state, route_binding_readiness,
        route_bound_display_content, route_display_content, visible_browser_window_proof,
        RemoteViewAcquisitionPlan, RemoteViewRouteBinding,
    };
    use crate::native::remote_view_attachability::refresh_remote_view_attachability;
    use crate::native::service_diagnostics::truncate_utf8;
    use crate::native::service_health::{
        persist_browser_recovery_started_in_repository,
        persist_closed_browser_health_in_repository,
        persist_current_browser_stale_health_in_repository,
        persist_reconciled_service_state_in_repository,
        persist_service_browser_record_in_repository, reconcile_service_state,
        retry_degraded_service_browser_in_state, retry_persisted_service_browser_in_repository,
        retry_service_browser_in_state, BrowserRecoveryPersistence, BrowserRecoveryPolicyConfig,
        BrowserRecoveryPolicySource, BrowserRecoveryPolicyValueSource, BrowserRecoveryReasonKind,
    };
    use crate::native::service_incidents::service_commands::{
        normalized_note, normalized_operator,
    };
    use crate::native::service_lifecycle::{
        profile_lease_telemetry, select_service_profile_for_request, service_profile_id,
        ProfileSelectionRequest, ServiceLaunchMetadata,
    };
    use crate::native::service_model::{
        retained_display_allocation_candidates, service_profile_allocations,
        service_profile_seeding_handoff, service_profile_sources, BrowserBuild,
        BrowserCapabilityRegistry, BrowserHealth as ServiceBrowserHealth,
        BrowserHost as ServiceBrowserHost, BrowserProcess, BrowserProfile, BrowserSession,
        BrowserTab, ControlInputProvider, DisplayAllocation, JobState as ServiceJobState,
        LeaseState, MonitorState, ProfileAllocationPolicy, ProfileClass, ProfileKeyringPolicy,
        ProfileLeaseDisposition, ProfileOrigin, ProfileSelectionReason, RemoteViewAcquisitionLease,
        RemoteViewHandoff, RemoteViewRoute, RoutePoolEntry, ServiceEntitySource, ServiceEvent,
        ServiceEventKind, ServiceState, ServiceTabHandle, SessionCleanupPolicy, TabLifecycle,
        ViewStream, ViewStreamProvider, ViewerLease,
    };
    use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
    use crate::native::service_trace::service_now_timestamp;
    use crate::native::state;
    use crate::runtime_profile::{
        clear_runtime_state, looks_like_path, read_devtools_port, read_runtime_state,
        runtime_profile_user_data_dir,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Map, Value};
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use time::{format_description::well_known::Rfc3339, OffsetDateTime};
    use tokio::sync::{broadcast, oneshot, RwLock};
    pub(crate) async fn handle_service_reconcile(cmd: &Value) -> Result<Value, String> {
        let mut service_state = cmd
            .get("serviceState")
            .cloned()
            .map(serde_json::from_value::<ServiceState>)
            .transpose()
            .map_err(|err| format!("Invalid serviceState: {}", err))?
            .unwrap_or_default();
        let before = service_state.clone();
        let summary = reconcile_service_state(&mut service_state).await;
        let route_pool_refresh = refresh_authoritative_route_pool(
            &mut service_state,
            cmd.get("authoritativeRoutePool"),
        )?;
        let reconciled_state = service_state.clone();
        let repository = LockedServiceStateRepository::default_json()?;
        persist_reconciled_service_state_in_repository(&repository, &before, &reconciled_state)?;
        Ok(json!(
            { "reconciled" : true, "browserCount" : summary.browser_count,
            "changedBrowsers" : summary.changed_browsers, "expiredSessionLeases" :
            summary.expired_session_leases.clone(), "expiredSessionLeaseCount" :
            summary.expired_session_leases.len(), "remoteViewRepair" : summary
            .remote_view_repair.to_json(), "routePoolRefresh" : route_pool_refresh,
            "service_state" : service_state, }
        ))
    }
    /// Refresh retained route definitions from a readiness-verified authoritative pool.
    ///
    /// Active allocations keep their lease state. A conflicting active route is left
    /// unchanged so reconciliation cannot redirect an in-use desktop.
    pub(crate) fn refresh_authoritative_route_pool(
        state: &mut ServiceState,
        authoritative_route_pool: Option<&Value>,
    ) -> Result<Value, String> {
        let Some(authoritative_route_pool) = authoritative_route_pool else {
            return Ok(json!(
                { "requested" : false, "authoritativeEntryCount" : 0,
                "insertedEntryIds" : [], "updatedEntryIds" : [], "unchangedEntryIds"
                : [], "skippedActiveConflictEntryIds" : [], }
            ));
        };
        let values = authoritative_route_pool
            .as_array()
            .ok_or("Invalid authoritativeRoutePool: expected a JSON array of route-pool entries")?;
        let mut seen_ids = BTreeSet::new();
        let mut entries = Vec::with_capacity(values.len());
        for value in values {
            let mut entry = serde_json::from_value::<RoutePoolEntry>(value.clone())
                .map_err(|err| format!("Invalid authoritativeRoutePool entry: {}", err))?;
            if entry.id.trim().is_empty() {
                return Err("Invalid authoritativeRoutePool entry: id is required".to_string());
            }
            if entry.route_id.trim().is_empty() {
                return Err(format!(
                    "Invalid authoritativeRoutePool entry '{}': routeId is required",
                    entry.id
                ));
            }
            if !seen_ids.insert(entry.id.clone()) {
                return Err(format!(
                    "Invalid authoritativeRoutePool: duplicate entry id '{}'",
                    entry.id
                ));
            }
            entry.current_route_allocation_id = None;
            entry.state = "available".to_string();
            entries.push(entry);
        }
        let mut inserted_entry_ids = Vec::new();
        let mut updated_entry_ids = Vec::new();
        let mut unchanged_entry_ids = Vec::new();
        let mut skipped_active_conflict_entry_ids = Vec::new();
        for authoritative in entries {
            let existing = state.route_pool.get(&authoritative.id).cloned();
            let active_conflict = existing.as_ref().is_some_and(|entry| {
                matches!(entry.state.as_str(), "checked_out" | "pending")
                    && entry.route_id != authoritative.route_id
            });
            if active_conflict {
                skipped_active_conflict_entry_ids.push(authoritative.id);
                continue;
            }
            let replacement = if let Some(existing) = existing.as_ref().filter(|entry| {
                matches!(entry.state.as_str(), "checked_out" | "pending")
                    && entry.route_id == authoritative.route_id
            }) {
                RoutePoolEntry {
                    state: existing.state.clone(),
                    current_route_allocation_id: existing.current_route_allocation_id.clone(),
                    ..authoritative
                }
            } else {
                authoritative
            };
            match existing {
                None => {
                    inserted_entry_ids.push(replacement.id.clone());
                    state.route_pool.insert(replacement.id.clone(), replacement);
                }
                Some(existing) if existing == replacement => {
                    unchanged_entry_ids.push(replacement.id);
                }
                Some(_) => {
                    updated_entry_ids.push(replacement.id.clone());
                    state.route_pool.insert(replacement.id.clone(), replacement);
                }
            }
        }
        state.refresh_derived_views();
        Ok(json!(
            { "requested" : true, "authoritativeEntryCount" : values.len(),
            "insertedEntryIds" : inserted_entry_ids, "updatedEntryIds" :
            updated_entry_ids, "unchangedEntryIds" : unchanged_entry_ids,
            "skippedActiveConflictEntryIds" : skipped_active_conflict_entry_ids, }
        ))
    }
    pub(crate) async fn handle_service_browser_close(
        cmd: &Value,
        state: &mut DaemonState,
    ) -> Result<Value, String> {
        let requested_browser_id = cmd
            .get("browserId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or("Missing browserId")?;
        let browser_id = service_browser_close_logical_browser_id(
            requested_browser_id,
            &state.session_id,
            state.runtime_owner_binding.as_ref(),
        )?;
        if state.browser.is_none() {
            return Err(format!(
                "Service browser {} is not attached to this control plane",
                browser_id
            ));
        }
        if cmd.get("connectionInstanceId").is_some() {
            use crate::native::service_profile_access_policy::{
                evaluate_profile_access, ProfileAccessEvaluation, ProfileIdentityAssurance,
                ProfilePermission,
            };
            let snapshot = LockedServiceStateRepository::default_json()?.load_snapshot()?;
            let profile_id = snapshot
                .browsers
                .get(&browser_id)
                .and_then(|browser| browser.profile_id.as_deref())
                .ok_or(
                    "service_browser_close_authority_denied: current browser profile is missing",
                )?;
            let principal = cmd
                .get("servicePrincipalId")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty());
            let subject = principal.or_else(|| {
                cmd.get("clientSubjectId")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
            });
            let (_, decision) = evaluate_profile_access(ProfileAccessEvaluation {
                profile_id,
                explicit_policy: snapshot
                    .profiles
                    .get(profile_id)
                    .and_then(|profile| profile.access_policy.as_ref()),
                subject_id: subject.map(str::to_string),
                assurance: if principal.is_some() {
                    ProfileIdentityAssurance::RegisteredCapability
                } else if subject.is_some() {
                    ProfileIdentityAssurance::SelfDeclared
                } else {
                    ProfileIdentityAssurance::Unknown
                },
                connection_instance_id: cmd
                    .get("connectionInstanceId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                permission: ProfilePermission::FullShutdown,
                operation: "service_browser_close",
                incompatible_occupancy: Vec::new(),
            });
            if !decision.allowed {
                return Err(format!("service_browser_close_authority_denied: expected=full_shutdown; observed=denied; profile={profile_id}; policyRevision={}; source=service_health.rs::handle_service_browser_close", decision.policy_revision));
            }
        }
        // Retained tab recovery defaults to detach so ordinary daemon teardown
        // preserves Chrome. An explicit Service browser close requests terminal
        // shutdown instead; handle_close still fences the current lifecycle owner
        // before approving process effects and records exact shutdown evidence.
        state.close_behavior = crate::native::action_runtime::runtime::CloseBehavior::CloseBrowser;
        let mut result = handle_close(state).await?;
        result["browserId"] = json!(browser_id);
        result["requestedBrowserId"] = json!(requested_browser_id);
        result["serviceOwned"] = json!(true);
        Ok(result)
    }

    /// Resolve the stable logical browser ID owned by this daemon route.
    ///
    /// Cooperative runtime transfer intentionally preserves the logical browser
    /// ID while replacing the daemon session route. Lifecycle callers may hold
    /// either identifier, but only the current effect-capable binding can join
    /// them. Unrelated and observation-only aliases remain rejected.
    pub(crate) fn service_browser_close_logical_browser_id(
        requested_browser_id: &str,
        daemon_session_id: &str,
        runtime_owner_binding: Option<&crate::runtime_owner_transfer::RuntimeOwnerBinding>,
    ) -> Result<String, String> {
        let route_browser_id = service_browser_id(daemon_session_id);
        let logical_browser_id = runtime_owner_binding
            .filter(|binding| {
                binding.effect_capable && binding.claim.daemon_session_route == daemon_session_id
            })
            .map(|binding| binding.claim.logical_browser_id.as_str())
            .unwrap_or(route_browser_id.as_str());
        if requested_browser_id != route_browser_id && requested_browser_id != logical_browser_id {
            return Err(format!(
                "service_browser_close can only close the active service browser {} through route {}; requested {}",
                logical_browser_id, route_browser_id, requested_browser_id
            ));
        }
        Ok(logical_browser_id.to_string())
    }
    pub(crate) async fn handle_service_browser_repair(cmd: &Value) -> Result<Value, String> {
        let browser_id = cmd
            .get("browserId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or("Missing browserId")?;
        let by = cmd.get("by").and_then(Value::as_str);
        let note = cmd.get("note").and_then(Value::as_str);
        let service_name = optional_command_string(cmd, "serviceName");
        let agent_name = optional_command_string(cmd, "agentName");
        let task_name = optional_command_string(cmd, "taskName");
        let actor = normalized_operator(by);
        let note = normalized_note(note);
        let timestamp = service_now_timestamp();
        let repository = LockedServiceStateRepository::default_json().map_err(|err| {
            if err.starts_with("Failed to") || err.starts_with("Invalid service state") {
                format!("Unable to load service state: {}", err)
            } else {
                err
            }
        })?;
        let (browser, incident) = repository.mutate(|state| {
            let health = state
                .browsers
                .get(browser_id)
                .map(|browser| browser.health)
                .ok_or_else(|| format!("Service browser not found: {}", browser_id))?;
            match health {
                ServiceBrowserHealth::Faulted => retry_service_browser_in_state(
                    state,
                    browser_id,
                    timestamp.as_str(),
                    actor.as_str(),
                    note.as_deref(),
                    service_name.as_deref(),
                    agent_name.as_deref(),
                    task_name.as_deref(),
                ),
                ServiceBrowserHealth::Degraded => retry_degraded_service_browser_in_state(
                    state,
                    browser_id,
                    timestamp.as_str(),
                    actor.as_str(),
                    note.as_deref(),
                    service_name.as_deref(),
                    agent_name.as_deref(),
                    task_name.as_deref(),
                ),
                _ => Err(format!(
                    "Service browser {} is not degraded or faulted; current health is {}",
                    browser_id,
                    service_browser_health_label(health)
                )),
            }
        })?;
        Ok(json!({ "repaired" : true, "browser" : browser, "incident" : incident, }))
    }
    pub(crate) fn service_browser_health_label(health: ServiceBrowserHealth) -> String {
        serde_json::to_value(health)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".to_string())
    }
    pub(crate) async fn handle_service_browser_retry(cmd: &Value) -> Result<Value, String> {
        let browser_id = cmd
            .get("browserId")
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
            .ok_or("Missing browserId")?;
        let by = cmd.get("by").and_then(|value| value.as_str());
        let note = cmd.get("note").and_then(|value| value.as_str());
        let service_name = optional_command_string(cmd, "serviceName");
        let agent_name = optional_command_string(cmd, "agentName");
        let task_name = optional_command_string(cmd, "taskName");
        let actor = normalized_operator(by);
        let note = normalized_note(note);
        let timestamp = service_now_timestamp();
        let repository = LockedServiceStateRepository::default_json().map_err(|err| {
            if err.starts_with("Failed to") || err.starts_with("Invalid service state") {
                format!("Unable to load service state: {}", err)
            } else {
                err
            }
        })?;
        let (retryable, incident) = retry_persisted_service_browser_in_repository(
            &repository,
            browser_id,
            &timestamp,
            &actor,
            note.as_deref(),
            service_name.as_deref(),
            agent_name.as_deref(),
            task_name.as_deref(),
        )?;
        Ok(json!(
            { "retryEnabled" : true, "browser" : retryable, "incident" : incident, }
        ))
    }
}
pub(crate) use service_commands::*;
#[cfg(test)]
#[path = "service_health/action_helper_tests.rs"]
mod action_helper_tests;
#[cfg(test)]
#[path = "service_health/reconcile_action_helper_tests.rs"]
mod reconcile_action_helper_tests;
