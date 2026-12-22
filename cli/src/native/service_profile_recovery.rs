//! Versioned profile diagnosis, repair, recovery, and scoped reset contracts.
//!
//! Planning consumes an authenticated principal identity and an immutable
//! Service State snapshot. It never persists state or launches a browser.
//! Repair and reset application use sealed plans, compare-and-swap current
//! evidence, and retain idempotent receipts. Runtime reset preserves profile
//! data, while authentication reset changes only one selected target and
//! requires manual seeding. Full profile-data reset remains unavailable until
//! backup restore and rollback are supported.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::future::Future;
use std::path::PathBuf;
#[cfg(not(target_os = "linux"))]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
use super::action_runtime::runtime::{
    adopt_protected_profile_browser, auto_launch_protected_profile, ProtectedProfileLaunchContext,
};
use super::action_runtime::runtime::{auto_launch, service_browser_id, DaemonState};
use super::service_lease_authority_adapter::issue_lease_effect_authorization_for_state;
use super::service_model::{
    profile_seeding_handoff_id, service_profile_seeding_handoff, BrowserProfile,
    ProfileReadinessState, ProfileSeedingHandoffRecord, ProfileSeedingHandoffState,
    ProfileSeedingMode, ServiceState,
};
use super::service_principal::{AuthenticatedServicePrincipal, ServicePrincipalProvenance};
use super::service_resources::load_service_state_for_maintenance;
use super::service_store::{LockedServiceStateRepository, ServiceStateRepository};
use super::service_trace::service_commands::service_now_timestamp;
use crate::runtime_owner_transfer::{CleanupObligationState, RuntimeLaneLifecycleState};
#[cfg(target_os = "linux")]
use agent_browser_lease_authority::{
    acquire_protected_ephemeral_profile_claim, authorize_protected_browser_launch,
    enroll_protected_profile, inspect_protected_profile_authority,
    prepare_protected_browser_adoption, reconcile_protected_browser_owner,
    ProtectedAuthorityObservationState, ProtectedBrowserAdoptionRequest,
    ProtectedBrowserLaunchRequest, ProtectedBrowserOwnerReconciliationRequest,
    ProtectedEphemeralProfileClaimRequest, ProtectedProfileEnrollmentRequest,
};
use agent_browser_lease_authority::{
    AcquireLeaseClaimRequest, LeaseClaimAcquisitionOutcome, LeaseClaimMode,
    LeaseEffectAuthorization, LeaseResourceKey,
};
pub(crate) use agent_browser_service_model::{
    ProfileAcquisitionState, ProfileResetReceipt, ProfileResetScope, RecoveryReceipt,
    PROFILE_RECOVERY_RECEIPT_SCHEMA_V1, PROFILE_RESET_RECEIPT_SCHEMA_V1,
};
use agent_browser_service_model::{
    ProfileReceiptReplayError, ProfileRecoveryReceiptIdentity, ProfileResetReceiptIdentity,
};

pub(crate) const PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1: &str =
    "agent-browser.profile-acquisition-outcome.v1";
pub(crate) const PROFILE_RECOVERY_PLAN_SCHEMA_V1: &str = "agent-browser.profile-recovery-plan.v1";
pub(crate) const PROFILE_MITIGATION_ACTION_SCHEMA_V1: &str =
    "agent-browser.profile-mitigation-action.v1";
pub(crate) const PROFILE_RESET_PLAN_SCHEMA_V1: &str = "agent-browser.profile-reset-plan.v1";

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProtectedExistingOwnerDisposition {
    Adopt,
    ReconcileThenColdLaunch,
    ReconstructCurrentHolder,
    ExactCurrentConflict,
    EffectChannelCustodyUnproven,
    PhysicalOccupancyUncertain,
}

#[cfg(target_os = "linux")]
fn protected_existing_owner_disposition(
    holder: ProtectedAuthorityObservationState,
    physical: ProtectedAuthorityObservationState,
    effect_channel: ProtectedAuthorityObservationState,
    requester_is_holder: bool,
) -> ProtectedExistingOwnerDisposition {
    match (holder, physical, effect_channel, requester_is_holder) {
        (_, ProtectedAuthorityObservationState::Stale, _, _) => {
            ProtectedExistingOwnerDisposition::ReconcileThenColdLaunch
        }
        (_, ProtectedAuthorityObservationState::Uncertain, _, _) => {
            ProtectedExistingOwnerDisposition::PhysicalOccupancyUncertain
        }
        (
            ProtectedAuthorityObservationState::Stale,
            ProtectedAuthorityObservationState::Current,
            ProtectedAuthorityObservationState::Absent,
            false,
        ) => ProtectedExistingOwnerDisposition::Adopt,
        (
            ProtectedAuthorityObservationState::Stale,
            ProtectedAuthorityObservationState::Current,
            _,
            false,
        ) => ProtectedExistingOwnerDisposition::EffectChannelCustodyUnproven,
        (
            ProtectedAuthorityObservationState::Current,
            ProtectedAuthorityObservationState::Current,
            _,
            true,
        ) => ProtectedExistingOwnerDisposition::ReconstructCurrentHolder,
        (
            ProtectedAuthorityObservationState::Current,
            ProtectedAuthorityObservationState::Current,
            _,
            false,
        ) => ProtectedExistingOwnerDisposition::ExactCurrentConflict,
        _ => ProtectedExistingOwnerDisposition::PhysicalOccupancyUncertain,
    }
}

pub(crate) fn recovery_profile_identity_digest(profile: &BrowserProfile) -> Result<String, String> {
    let profile_hint = profile
        .user_data_dir
        .as_deref()
        .ok_or_else(|| "profile_recovery_identity_unavailable".to_string())?;
    crate::runtime_profile::resolved_profile_identity_digest(profile_hint, &profile.id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MitigationActionType {
    SupersedeTerminalOwner,
    SupersedeInertOwner,
    ReconcileExactPrincipalProfileIdentity,
    ReconcileLegacyPrincipal,
    BindOwnerPrincipalAuthority,
    RepairOwnerGenerationBinding,
    ReleaseExpiredOwnerlessLease,
    AdoptExactLiveBrowser,
    RepairSubordinateProfileBinding,
    RepairIndependentRouteIdentity,
    FinalizeTerminalInstallationBookkeeping,
    RetireInertBrowserRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MitigationApplyPosture {
    AutomaticConclusive,
    ReviewedExactGraph,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MitigationActionDescriptor {
    pub(crate) action_type: MitigationActionType,
    pub(crate) recovery_class: String,
    /// Existing or planned server-owned action that performs the guarded
    /// mutation. Clients must discover this value instead of deriving an
    /// executor from blocker text.
    pub(crate) executor_action: String,
    pub(crate) apply_posture: MitigationApplyPosture,
    pub(crate) effect_authority: RecoveryEffectAuthority,
    pub(crate) blocker_codes: Vec<String>,
    pub(crate) preconditions: Vec<String>,
    pub(crate) compensation: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryEffectAuthority {
    ExactProfileGraph,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AcquisitionRecoveryPolicy {
    PlanOnly,
    AutoApplyConclusive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileAcquisitionIntent {
    /// This identifier must come from the authenticated service-principal
    /// layer. Recovery planning never accepts caller-authored authority.
    pub(crate) principal_id: String,
    pub(crate) profile_id: String,
    pub(crate) service_name: String,
    pub(crate) agent_name: String,
    pub(crate) task_name: String,
    pub(crate) target_service_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecoveryIdentityJoins {
    pub(crate) principal_id: String,
    pub(crate) profile_id: String,
    pub(crate) profile_identity_digest: String,
    pub(crate) lifecycle_owner_id: String,
    pub(crate) lifecycle_owner_generation: u64,
    pub(crate) durable_browser_id: String,
    pub(crate) daemon_session_route: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) service_session_id: Option<String>,
    pub(crate) process_instance_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) presentation_route_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DominantBlocker {
    pub(crate) code: String,
    pub(crate) recoverable: bool,
    pub(crate) detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecoveryEvidence {
    pub(crate) code: String,
    pub(crate) subject_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MitigationAction {
    pub(crate) schema_version: String,
    pub(crate) action_id: String,
    pub(crate) action_type: MitigationActionType,
    pub(crate) effect_authority: RecoveryEffectAuthority,
    pub(crate) preconditions: Vec<String>,
    pub(crate) expected_postconditions: Vec<String>,
    pub(crate) compensation: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecoveryPlan {
    pub(crate) schema_version: String,
    pub(crate) plan_id: String,
    pub(crate) recovery_id: String,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) idempotency_key_digest: String,
    pub(crate) service_state_revision: u64,
    pub(crate) runtime_owner_revision: u64,
    pub(crate) producer_build_identity: Value,
    pub(crate) identities: RecoveryIdentityJoins,
    pub(crate) dominant_blocker: DominantBlocker,
    pub(crate) evidence: Vec<RecoveryEvidence>,
    pub(crate) actions: Vec<MitigationAction>,
    pub(crate) original_intent: ProfileAcquisitionIntent,
    pub(crate) integrity_seal: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileResetPlan {
    pub(crate) schema_version: String,
    pub(crate) plan_id: String,
    pub(crate) reset_id: String,
    pub(crate) created_at: String,
    pub(crate) expires_at: String,
    pub(crate) idempotency_key_digest: String,
    pub(crate) service_state_revision: u64,
    pub(crate) runtime_owner_revision: u64,
    pub(crate) producer_build_identity: Value,
    pub(crate) principal_id: String,
    pub(crate) profile_id: String,
    pub(crate) profile_identity_digest: String,
    pub(crate) scope: ProfileResetScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target_service_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) owner_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) owner_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) browser_id: Option<String>,
    pub(crate) evidence_digest: String,
    pub(crate) proposed_effects: Vec<String>,
    pub(crate) preserved_data: Vec<String>,
    pub(crate) integrity_seal: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProfileAcquisitionRetryResult {
    pub(crate) browser_id: String,
    pub(crate) daemon_session_route: String,
}

fn profile_acquisition_retry_command(
    intent: &ProfileAcquisitionIntent,
    daemon_session_route: &str,
) -> Value {
    profile_acquisition_retry_command_with_claim(intent, daemon_session_route, None)
}

#[cfg(target_os = "linux")]
fn protected_profile_acquisition_launch_command(
    intent: &ProfileAcquisitionIntent,
    daemon_session_route: &str,
    profile_path: &str,
) -> Value {
    profile_acquisition_recovery_launch_command(intent, daemon_session_route, profile_path)
}

fn profile_acquisition_recovery_launch_command(
    intent: &ProfileAcquisitionIntent,
    daemon_session_route: &str,
    profile_path: &str,
) -> Value {
    let mut command = profile_acquisition_retry_command(intent, daemon_session_route);
    command["profile"] = json!(profile_path);
    command
}

fn profile_acquisition_retry_command_with_claim(
    intent: &ProfileAcquisitionIntent,
    daemon_session_route: &str,
    lease_effect_authorization: Option<&LeaseEffectAuthorization>,
) -> Value {
    let service_name = if intent.service_name.trim().is_empty() {
        intent.principal_id.as_str()
    } else {
        intent.service_name.as_str()
    };
    let mut command = json!({
        "action": "tab_new",
        "profileId": intent.profile_id,
        "serviceName": service_name,
        "agentName": intent.agent_name,
        "taskName": intent.task_name,
        "targetServiceIds": intent.target_service_ids,
        "sessionName": daemon_session_route,
        "clientSubjectId": intent.principal_id,
        "identityAssurance": "registered-capability",
        "servicePrincipalId": intent.principal_id,
        "servicePrincipalProvenance": "registered_capability",
    });
    if let Some(authorization) = lease_effect_authorization {
        command["leaseEffectAuthorization"] = json!(authorization);
        command["leaseEffectOperationId"] = json!(authorization.operation_idempotency_key());
    }
    command
}

fn profile_acquisition_retry_route(
    state: &ServiceState,
    authority: &AuthenticatedServicePrincipal,
) -> Result<String, String> {
    let profile = state
        .profiles
        .get(&authority.profile_id)
        .ok_or_else(|| "profile_recovery_profile_missing".to_string())?;
    let profile_identity_digest = recovery_profile_identity_digest(profile)?;
    state
        .runtime_owner_registry
        .owner(&profile_identity_digest)
        .map(|owner| owner.daemon_session_route.clone())
        .or_else(|| super::authenticated_cold_session_name(authority, profile))
        .ok_or_else(|| "profile_acquisition_daemon_route_unavailable".to_string())
}

pub(crate) fn profile_acquisition_daemon_route(command: &Value) -> Result<String, String> {
    if command.get("sessionName").is_some() {
        return Err("profile_acquisition_client_route_forbidden".to_string());
    }
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let profile_id = required_command_string(command, "profileId")?;
    let raw_capability = profile_capability_from_command(command)?;
    #[cfg(target_os = "linux")]
    {
        let profile = snapshot
            .profiles
            .get(profile_id)
            .ok_or_else(|| "profile_acquisition_profile_missing".to_string())?;
        let enrollment = enroll_profile_with_protected_authority(profile, &raw_capability)?;
        Ok(protected_profile_daemon_route(
            &enrollment.principal_id,
            profile_id,
        ))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let authority = snapshot
            .authenticate_profile_capability(&raw_capability, Some(profile_id))
            .map_err(|error| format!("profile_acquisition_principal_{}", error.code.as_str()))?;
        let profile = snapshot
            .profiles
            .get(&authority.profile_id)
            .ok_or_else(|| "profile_acquisition_profile_missing".to_string())?;
        super::authenticated_cold_session_name(&authority, profile)
            .ok_or_else(|| "profile_acquisition_daemon_route_unavailable".to_string())
    }
}

#[cfg(target_os = "linux")]
fn enroll_profile_with_protected_authority(
    profile: &BrowserProfile,
    raw_capability: &str,
) -> Result<agent_browser_lease_authority::ProtectedProfileEnrollment, String> {
    let profile_path = profile
        .user_data_dir
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "profile_acquisition_profile_identity_unavailable".to_string())?;
    let mut enrollment_hasher = Sha256::new();
    enrollment_hasher.update(profile.id.as_bytes());
    enrollment_hasher.update(b"\0");
    enrollment_hasher.update(profile_path.as_bytes());
    enrollment_hasher.update(b"\0");
    enrollment_hasher.update(raw_capability.as_bytes());
    enroll_protected_profile(&ProtectedProfileEnrollmentRequest {
        raw_capability: raw_capability.to_string(),
        profile_id: profile.id.clone(),
        profile_path: profile_path.to_string(),
        idempotency_key: format!(
            "protected-profile-enrollment:{:x}",
            enrollment_hasher.finalize()
        ),
    })
}

#[cfg(target_os = "linux")]
fn protected_profile_daemon_route(principal_id: &str, profile_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(principal_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(profile_id.as_bytes());
    let suffix = hasher
        .finalize()
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("principal-profile-{suffix}")
}

pub(crate) fn profile_recovery_apply_daemon_route(command: &Value) -> Result<String, String> {
    let plan = recovery_plan_from_command(command)?;
    let requested_route = required_command_string(command, "sessionName")?;
    if requested_route != plan.identities.daemon_session_route {
        return Err("profile_recovery_daemon_route_mismatch".to_string());
    }
    let raw_capability = profile_capability_from_command(command)?;
    verify_plan_integrity(&plan, raw_capability.as_bytes())?;
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let authority = snapshot
        .authenticate_profile_capability(&raw_capability, Some(&plan.identities.profile_id))
        .map_err(|error| format!("profile_recovery_principal_{}", error.code.as_str()))?;
    if authority.principal_id != plan.identities.principal_id
        || authority.principal_id != plan.original_intent.principal_id
    {
        return Err("profile_recovery_principal_mismatch".to_string());
    }
    Ok(plan.identities.daemon_session_route)
}

fn bind_acquired_profile_principal<R: ServiceStateRepository>(
    repository: &R,
    authority: &AuthenticatedServicePrincipal,
    daemon_session_route: &str,
) -> Result<(), String> {
    repository.mutate(|state| {
        let profile = state
            .profiles
            .get(&authority.profile_id)
            .ok_or_else(|| "profile_recovery_profile_missing".to_string())?;
        let profile_identity_digest = recovery_profile_identity_digest(profile)?;
        let owner_generation = state
            .runtime_owner_registry
            .owner(&profile_identity_digest)
            .filter(|owner| {
                owner.state == crate::runtime_owner_transfer::ProfileOwnerState::Ready
                    && owner.daemon_session_route == daemon_session_route
            })
            .map(|owner| owner.owner_generation)
            .ok_or_else(|| "profile_acquisition_retry_owner_missing".to_string())?;
        let principal_binding = crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
            principal_id: authority.principal_id.clone(),
            profile_id: authority.profile_id.clone(),
            profile_identity_digest: profile_identity_digest.clone(),
            capability_id: authority.capability_id.clone(),
            provenance: authority.provenance,
            owner_generation,
        };
        let existing_binding = state
            .runtime_owner_registry
            .principal_bindings()
            .get(&profile_identity_digest);
        let same_capability_authority = existing_binding.is_some_and(|binding| {
            binding.principal_id == principal_binding.principal_id
                && binding.profile_id == principal_binding.profile_id
                && binding.capability_id == principal_binding.capability_id
                && binding.provenance == principal_binding.provenance
        });
        let binding_result = if same_capability_authority {
            state
                .runtime_owner_registry
                .refresh_principal_authority(principal_binding)
        } else {
            state
                .runtime_owner_registry
                .bind_principal_authority(principal_binding)
        };
        binding_result
            .map_err(|error| format!("profile_acquisition_owner_binding_failed:{error:?}"))?;
        let session = state
            .sessions
            .get_mut(daemon_session_route)
            .ok_or_else(|| "profile_acquisition_retry_session_missing".to_string())?;
        session.principal_id = Some(authority.principal_id.clone());
        session.principal_provenance = Some(authority.provenance);
        let tab_ids = session.tab_ids.clone();
        for tab_id in tab_ids {
            if let Some(tab) = state.tabs.get_mut(&tab_id) {
                tab.principal_id = Some(authority.principal_id.clone());
                tab.principal_provenance = Some(authority.provenance);
            }
        }
        Ok(())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveryApplyOutcome {
    pub(crate) receipt: RecoveryReceipt,
    pub(crate) acquisition: ProfileAcquisitionOutcome,
    pub(crate) replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProfileAcquisitionOutcome {
    pub(crate) schema_version: String,
    pub(crate) state: ProfileAcquisitionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dominant_blocker: Option<DominantBlocker>,
    pub(crate) automatic: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) browser_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) daemon_session_route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) recovery: Option<RecoveryPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_action: Option<String>,
    pub(crate) evidence: Vec<RecoveryEvidence>,
}

/// Return the server-owned mitigation registry. Clients discover new actions
/// from this contract and never infer effect authority from reason-code text.
pub(crate) fn mitigation_action_registry() -> Vec<MitigationActionDescriptor> {
    vec![
        descriptor(
            MitigationActionType::SupersedeTerminalOwner,
            "supersede_terminal_owner",
            "service_profile_acquire",
            MitigationApplyPosture::AutomaticConclusive,
            &[
                "terminal_replacement_route_inconsistent",
                "terminal_owner_cleanup_satisfied",
            ],
            &[
                "terminal_cleanup_satisfied",
                "exact_process_absence_proven",
                "foreign_lease_absent",
            ],
            &["retain_exact_cleanup_obligation_on_uncertain_effect"],
        ),
        descriptor(
            MitigationActionType::SupersedeInertOwner,
            "supersede_ready_inert_owner",
            "service_profile_repair_apply",
            MitigationApplyPosture::ReviewedExactGraph,
            &["runtime_browser_record_missing"],
            &[
                "profile_identity_digest_matches",
                "owner_generation_matches",
                "exact_process_absence_proven",
                "profile_lock_cleanup_safe",
                "foreign_lease_absent",
            ],
            &["retain_exact_cleanup_obligation_on_uncertain_effect"],
        ),
        descriptor(
            MitigationActionType::ReconcileExactPrincipalProfileIdentity,
            "reconcile_exact_principal_profile_identity",
            "service_profile_acquire",
            MitigationApplyPosture::ReviewedExactGraph,
            &[
                "existing_session_profile_identity_unproven",
                "existing_session_profile_identity_inconsistent",
            ],
            &[
                "profile_capability_current",
                "current_process_identity_matches",
                "foreign_principal_absent",
            ],
            &["retain_existing_binding_on_compare_and_swap_failure"],
        ),
        descriptor(
            MitigationActionType::RepairSubordinateProfileBinding,
            "repair_exact_subordinate_binding",
            "service_profile_lease_reconcile_apply",
            MitigationApplyPosture::ReviewedExactGraph,
            &["existing_session_profile_identity_inconsistent"],
            &[
                "profile_capability_current",
                "browser_session_profile_join_unique",
            ],
            &["preserve_subordinate_work_as_blocked"],
        ),
        descriptor(
            MitigationActionType::ReconcileLegacyPrincipal,
            "reconcile_exact_principal_capability",
            "service_profile_lease_rejoin",
            MitigationApplyPosture::ReviewedExactGraph,
            &["legacy_principal_unproven"],
            &["profile_capability_current", "one_exact_uncontested_owner"],
            &["preserve_legacy_principal_evidence"],
        ),
        descriptor(
            MitigationActionType::BindOwnerPrincipalAuthority,
            "rejoin_exact_owner_principal",
            "service_profile_lease_rejoin",
            MitigationApplyPosture::ReviewedExactGraph,
            &["runtime_owner_principal_binding_missing"],
            &[
                "owner_ready",
                "owner_generation_current",
                "profile_capability_current",
            ],
            &["leave_owner_unbound_on_compare_and_swap_failure"],
        ),
        descriptor(
            MitigationActionType::RepairOwnerGenerationBinding,
            "compare_and_swap_principal_owner_binding",
            "service_profile_lease_reconcile_apply",
            MitigationApplyPosture::ReviewedExactGraph,
            &["owner_generation_or_binding_mismatch"],
            &[
                "same_principal_profile_capability",
                "new_owner_generation_ready",
            ],
            &["preserve_prior_binding_on_stale_generation"],
        ),
        descriptor(
            MitigationActionType::ReleaseExpiredOwnerlessLease,
            "release_expired_ownerless_lease",
            "service_profile_lease_release",
            MitigationApplyPosture::AutomaticConclusive,
            &["expired_ownerless_lease"],
            &["lease_expired", "owner_absent", "subordinate_work_absent"],
            &["restore_exact_lease_from_receipt_on_persistence_failure"],
        ),
        descriptor(
            MitigationActionType::AdoptExactLiveBrowser,
            "adopt_exact_live_browser",
            "external_byop_adopt",
            MitigationApplyPosture::ReviewedExactGraph,
            &["exact_live_browser_unowned"],
            &[
                "process_identity_current",
                "profile_identity_exact",
                "foreign_owner_absent",
            ],
            &["remove_only_new_owner_binding_on_adoption_failure"],
        ),
        descriptor(
            MitigationActionType::RepairSubordinateProfileBinding,
            "repair_subordinate_browser_session_profile_binding",
            "service_profile_lease_reconcile_apply",
            MitigationApplyPosture::ReviewedExactGraph,
            &["subordinate_browser_session_profile_mismatch"],
            &[
                "principal_authority_current",
                "browser_session_profile_join_unique",
            ],
            &["preserve_subordinate_work_as_blocked"],
        ),
        descriptor(
            MitigationActionType::RepairIndependentRouteIdentity,
            "acquire_route_bound_manual_seeding_handoff",
            "service_profile_manual_seeding_acquire",
            MitigationApplyPosture::ReviewedExactGraph,
            &[
                "presentation_route_identity_unproven",
                "independent_route_stale",
            ],
            &["browser_identity_exact", "route_unreferenced_or_same_owner"],
            &["restore_prior_route_binding_or_quarantine_exact_route"],
        ),
        descriptor(
            MitigationActionType::FinalizeTerminalInstallationBookkeeping,
            "finalize_terminal_installation_bookkeeping",
            "install_transactions_close",
            MitigationApplyPosture::AutomaticConclusive,
            &["terminal_installation_transaction"],
            &[
                "installation_effect_terminal",
                "selected_generation_unchanged",
            ],
            &["retain_exact_install_recovery_obligation"],
        ),
        descriptor(
            MitigationActionType::RetireInertBrowserRecord,
            "review_exact_inert_record_retirement",
            "service_browser_retirement_apply",
            MitigationApplyPosture::ReviewedExactGraph,
            &["live_browser_missing_pid", "fixture_shaped_browser_record"],
            &[
                "process_authority_absent",
                "managed_runtime_authority_absent",
                "references_absent",
            ],
            &["replay_receipt_without_broad_cleanup"],
        ),
    ]
}

pub(crate) fn profile_blocker_dominance_order() -> &'static [&'static str] {
    &[
        "live_foreign_principal_authority",
        "existing_session_profile_identity_inconsistent",
        "existing_session_profile_identity_unproven",
        "legacy_principal_unproven",
        "runtime_owner_principal_binding_missing",
        "owner_generation_or_binding_mismatch",
        "subordinate_browser_session_profile_mismatch",
        "expired_ownerless_lease",
        "presentation_route_identity_unproven",
        "terminal_installation_transaction",
    ]
}

pub(crate) fn dominant_profile_blocker<'a>(
    codes: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    let codes = codes.into_iter().collect::<std::collections::BTreeSet<_>>();
    profile_blocker_dominance_order()
        .iter()
        .find(|candidate| codes.contains(**candidate))
        .map(|value| (*value).to_string())
}

fn descriptor(
    action_type: MitigationActionType,
    recovery_class: &str,
    executor_action: &str,
    apply_posture: MitigationApplyPosture,
    blocker_codes: &[&str],
    preconditions: &[&str],
    compensation: &[&str],
) -> MitigationActionDescriptor {
    MitigationActionDescriptor {
        action_type,
        recovery_class: recovery_class.to_string(),
        executor_action: executor_action.to_string(),
        apply_posture,
        effect_authority: RecoveryEffectAuthority::ExactProfileGraph,
        blocker_codes: blocker_codes
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        preconditions: preconditions
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        compensation: compensation
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
    }
}

/// Classify one authenticated profile acquisition intent without performing
/// browser, route, or repository effects. The caller supplies identity from
/// the capability authentication layer, never from caller-authored labels.
pub(crate) fn plan_profile_acquisition(
    state: &ServiceState,
    intent: ProfileAcquisitionIntent,
    created_at: &str,
    expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
) -> Result<ProfileAcquisitionOutcome, String> {
    let profile = state
        .profiles
        .get(&intent.profile_id)
        .ok_or_else(|| "profile_recovery_profile_missing".to_string())?;
    let profile_identity_digest = recovery_profile_identity_digest(profile)?;
    let owner = state.runtime_owner_registry.owner(&profile_identity_digest);
    let Some(owner) = owner else {
        return Ok(blocked_outcome_with_recourse(
            "runtime_owner_missing",
            true,
            "No lifecycle owner is registered for the exact profile identity.",
            "register_exact_profile_owner",
            Vec::new(),
        ));
    };
    let lifecycle = state
        .runtime_owner_registry
        .lifecycle_records()
        .get(&owner.browser_id);
    let Some(lifecycle) = lifecycle else {
        return Ok(blocked_outcome_with_recourse(
            "runtime_owner_lifecycle_missing",
            true,
            "The exact lifecycle owner has no matching lifecycle record.",
            "inspect_or_reconcile_exact_profile_graph",
            vec![RecoveryEvidence {
                code: "lifecycle_record_missing".to_string(),
                subject_id: owner.browser_id.clone(),
            }],
        ));
    };
    let process_proven = state
        .browsers
        .get(&owner.browser_id)
        .and_then(|browser| browser.pid)
        .is_some();
    let binding = state
        .runtime_owner_registry
        .principal_bindings()
        .get(&profile_identity_digest);

    if process_proven && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Ready {
        if let Some(binding) = binding {
            if binding.principal_id != intent.principal_id {
                return Ok(blocked_outcome_with_recourse(
                    &dominant_profile_blocker(["live_foreign_principal_authority"])
                        .expect("foreign principal blocker is in the dominance registry"),
                    false,
                    "A different authenticated principal has current process-backed authority for this profile.",
                    "wait_or_coordinate_with_current_principal",
                    vec![
                        RecoveryEvidence {
                            code: "current_process_proven".to_string(),
                            subject_id: owner.browser_id.clone(),
                        },
                        RecoveryEvidence {
                            code: "foreign_principal_binding_current".to_string(),
                            subject_id: binding.principal_id.clone(),
                        },
                    ],
                ));
            }
            if binding.profile_id == intent.profile_id
                && binding.owner_generation == owner.owner_generation
                && lifecycle.profile_identity_digest == profile_identity_digest
                && lifecycle.owner_generation == owner.owner_generation
            {
                return Ok(ProfileAcquisitionOutcome {
                    schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
                    state: ProfileAcquisitionState::Acquired,
                    dominant_blocker: None,
                    automatic: false,
                    browser_id: Some(owner.browser_id.clone()),
                    daemon_session_route: Some(owner.daemon_session_route.clone()),
                    recovery: None,
                    next_action: None,
                    evidence: vec![
                        RecoveryEvidence {
                            code: "current_process_proven".to_string(),
                            subject_id: owner.browser_id.clone(),
                        },
                        RecoveryEvidence {
                            code: "principal_binding_current".to_string(),
                            subject_id: binding.principal_id.clone(),
                        },
                    ],
                });
            }
        }
        return plan_principal_reconciliation(
            state,
            intent,
            profile_identity_digest,
            owner,
            binding.is_some(),
            created_at,
            expires_at,
            idempotency_key,
            seal_key,
        );
    }

    plan_terminal_owner_recovery(
        state,
        intent,
        created_at,
        expires_at,
        idempotency_key,
        seal_key,
    )
}

/// Coordinate planning and the one conclusive automatic recovery class. A
/// successful recovery always retries the original acquisition intent exactly
/// once through the supplied effect boundary.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn coordinate_profile_acquisition<R, F, Fut>(
    repository: &R,
    intent: ProfileAcquisitionIntent,
    created_at: &str,
    expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
    policy: AcquisitionRecoveryPolicy,
    retry_acquisition: F,
) -> Result<ProfileAcquisitionOutcome, String>
where
    R: ServiceStateRepository,
    F: FnOnce(ProfileAcquisitionIntent) -> Fut,
    Fut: Future<Output = Result<ProfileAcquisitionRetryResult, String>>,
{
    let outcome = plan_profile_acquisition(
        &repository.load_snapshot()?,
        intent.clone(),
        created_at,
        expires_at,
        idempotency_key,
        seal_key,
    )?;
    if policy != AcquisitionRecoveryPolicy::AutoApplyConclusive {
        return Ok(outcome);
    }
    if outcome
        .dominant_blocker
        .as_ref()
        .is_some_and(|blocker| blocker.code == "runtime_owner_missing")
    {
        let acquired = retry_acquisition(intent.clone()).await?;
        let mut verified = plan_profile_acquisition(
            &repository.load_snapshot()?,
            intent,
            created_at,
            expires_at,
            idempotency_key,
            seal_key,
        )?;
        if verified.state != ProfileAcquisitionState::Acquired
            || verified.browser_id.as_deref() != Some(acquired.browser_id.as_str())
            || verified.daemon_session_route.as_deref()
                != Some(acquired.daemon_session_route.as_str())
        {
            return Err("profile_acquisition_initial_owner_postcondition_failed".to_string());
        }
        verified.automatic = true;
        verified.evidence.push(RecoveryEvidence {
            code: "initial_owner_registered".to_string(),
            subject_id: acquired.browser_id,
        });
        return Ok(verified);
    }
    let Some(plan) = outcome.recovery.as_ref() else {
        return Ok(outcome);
    };
    let conclusive = plan.actions.len() == 1
        && plan.actions[0].action_type == MitigationActionType::SupersedeTerminalOwner
        && plan.dominant_blocker.code == "terminal_owner_cleanup_satisfied";
    if !conclusive {
        return Ok(outcome);
    }
    apply_terminal_owner_recovery(repository, plan, created_at, seal_key, retry_acquisition)
        .await
        .map(|applied| applied.acquisition)
}

#[allow(clippy::too_many_arguments)]
fn acquire_profile_claim_for_intent<R: ServiceStateRepository>(
    repository: &R,
    raw_capability: &str,
    intent: &ProfileAcquisitionIntent,
    created_at: &str,
    recovery_expires_at: &str,
    claim_expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
) -> Result<LeaseClaimAcquisitionOutcome, String> {
    let boot_epoch = crate::process_identity::current_boot_epoch();
    repository.mutate(|state| {
        let authority = state
            .authenticate_profile_capability(raw_capability, Some(&intent.profile_id))
            .map_err(|error| format!("profile_acquisition_principal_{}", error.code.as_str()))?;
        if authority.principal_id != intent.principal_id {
            return Err("profile_acquisition_principal_mismatch".to_string());
        }
        let owner_generation = state
            .profiles
            .get(&intent.profile_id)
            .and_then(|profile| recovery_profile_identity_digest(profile).ok())
            .and_then(|digest| state.runtime_owner_registry.owner(&digest))
            .map(|owner| owner.owner_generation);
        let request = AcquireLeaseClaimRequest {
            resource: LeaseResourceKey::profile(&intent.profile_id),
            parent_claim_id: None,
            principal_id: authority.principal_id,
            capability_id: authority.capability_id,
            capability_revision: authority.capability_revision,
            mode: LeaseClaimMode::Ephemeral,
            expected_claim_revision: state
                .lease_authority()
                .current_claim_revision(&LeaseResourceKey::profile(&intent.profile_id), created_at),
            idempotency_key: idempotency_key.to_string(),
            now: created_at.to_string(),
            expires_at: claim_expires_at.to_string(),
            transition_deadline: None,
            recovery_controller_id: None,
            boot_epoch: boot_epoch.clone(),
            owner_generation,
        };
        if let Some(replayed) = state
            .lease_authority()
            .replay_acquisition(&request)
            .map_err(|error| format!("lease_authority_{}", error.as_str()))?
        {
            return Ok(replayed);
        }
        let preflight = plan_profile_acquisition(
            state,
            intent.clone(),
            created_at,
            recovery_expires_at,
            idempotency_key,
            seal_key,
        )?;
        let preflight_allows_claim = preflight.state == ProfileAcquisitionState::Acquired
            || preflight
                .dominant_blocker
                .as_ref()
                .is_some_and(|blocker| blocker.code == "runtime_owner_missing");
        if !preflight_allows_claim {
            let code = preflight
                .dominant_blocker
                .as_ref()
                .map(|blocker| blocker.code.as_str())
                .unwrap_or("not_admitted");
            let failure = match code {
                "runtime_owner_lifecycle_missing" => {
                    "profile_acquisition_preflight_runtime_owner_lifecycle_missing"
                }
                "live_foreign_principal_authority" => {
                    "profile_acquisition_preflight_live_foreign_principal_authority"
                }
                "existing_session_profile_identity_inconsistent" => {
                    "profile_acquisition_preflight_existing_session_profile_identity_inconsistent"
                }
                "existing_session_profile_identity_unproven" => {
                    "profile_acquisition_preflight_existing_session_profile_identity_unproven"
                }
                "runtime_browser_record_missing" => {
                    "profile_acquisition_preflight_runtime_browser_record_missing"
                }
                "terminal_owner_cleanup_satisfied" => {
                    "profile_acquisition_preflight_terminal_owner_cleanup_satisfied"
                }
                "terminal_owner_evidence_incomplete" => {
                    "profile_acquisition_preflight_terminal_owner_evidence_incomplete"
                }
                _ => "profile_acquisition_preflight_unclassified",
            };
            // This describes the existing refusal, never new authority. Retain
            // an unknown blocker only as a bounded token, not private prose.
            let blocker = if code.len() <= 128
                && !code.is_empty()
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                code
            } else {
                "unclassified"
            };
            return Err(format!("{failure}: blocker={blocker}"));
        }
        state
            .acquire_lease_claim_with_receipt(request)
            .map_err(|error| format!("lease_authority_{}", error.as_str()))
    })
}

#[allow(clippy::too_many_arguments)]
fn replay_profile_claim_for_intent<R: ServiceStateRepository>(
    repository: &R,
    raw_capability: &str,
    intent: &ProfileAcquisitionIntent,
    created_at: &str,
    claim_expires_at: &str,
    idempotency_key: &str,
) -> Result<Option<LeaseClaimAcquisitionOutcome>, String> {
    let state = repository.load_snapshot()?;
    let authority = state
        .authenticate_profile_capability(raw_capability, Some(&intent.profile_id))
        .map_err(|error| format!("profile_acquisition_principal_{}", error.code.as_str()))?;
    if authority.principal_id != intent.principal_id {
        return Err("profile_acquisition_principal_mismatch".to_string());
    }
    let owner_generation = state
        .profiles
        .get(&intent.profile_id)
        .and_then(|profile| recovery_profile_identity_digest(profile).ok())
        .and_then(|digest| state.runtime_owner_registry.owner(&digest))
        .map(|owner| owner.owner_generation);
    let request = AcquireLeaseClaimRequest {
        resource: LeaseResourceKey::profile(&intent.profile_id),
        parent_claim_id: None,
        principal_id: authority.principal_id,
        capability_id: authority.capability_id,
        capability_revision: authority.capability_revision,
        mode: LeaseClaimMode::Ephemeral,
        expected_claim_revision: state
            .lease_authority()
            .current_claim_revision(&LeaseResourceKey::profile(&intent.profile_id), created_at),
        idempotency_key: idempotency_key.to_string(),
        now: created_at.to_string(),
        expires_at: claim_expires_at.to_string(),
        transition_deadline: None,
        recovery_controller_id: None,
        boot_epoch: crate::process_identity::current_boot_epoch(),
        owner_generation,
    };
    state
        .lease_authority()
        .replay_acquisition(&request)
        .map_err(|error| format!("lease_authority_{}", error.as_str()))
}

/// Executes the no-launch plan and status operations, or the exact
/// terminal-owner apply operation, for the public recovery command surface.
/// The raw profile capability is consumed only for authentication and plan
/// sealing. It is never copied into Service State, receipts, or launch input.
pub(crate) async fn handle_service_profile_recovery_command(
    command: &Value,
    daemon_state: &mut DaemonState,
) -> Result<Value, String> {
    match required_command_string(command, "action")? {
        "service_profile_diagnose" => diagnose_profile_command(command),
        "service_profile_acquire" => acquire_profile_command(command, daemon_state).await,
        "service_profile_recovery_plan" | "service_profile_repair_plan" => {
            plan_profile_recovery_command(command)
        }
        "service_profile_recovery_status" => status_profile_recovery_command(command),
        "service_profile_recovery_apply" | "service_profile_repair_apply" => {
            apply_profile_recovery_command(command, daemon_state).await
        }
        "service_profile_reset_plan" => plan_profile_reset_command(command),
        "service_profile_reset_apply" => apply_profile_reset_command(command),
        action => Err(format!("Unsupported profile recovery command: {action}")),
    }
}

fn diagnose_profile_command(command: &Value) -> Result<Value, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let profile_id = required_command_string(command, "profileId")?;
    let observed_at = service_now_timestamp();
    let correlation_id = required_command_string(command, "id")?;
    serde_json::to_value(super::diagnosis::diagnose_service_profile(
        &snapshot,
        profile_id,
        &observed_at,
        correlation_id,
    )?)
    .map_err(|error| format!("service_profile_diagnosis_serialization_failed:{error}"))
}

fn profile_lifecycle_trace(command: &Value, profile_id: &str) -> Value {
    let request_id = optional_command_string(command, "requestId")
        .or_else(|| optional_command_string(command, "id"));
    let job_id = optional_command_string(command, "jobId").or_else(|| request_id.clone());
    json!({
        "requestId": request_id,
        "jobId": job_id,
        "profileId": profile_id,
        "eventFilter": { "profileId": profile_id },
        "incidentFilter": { "profileId": profile_id },
    })
}

#[cfg(target_os = "linux")]
async fn acquire_profile_command(
    command: &Value,
    daemon_state: &mut DaemonState,
) -> Result<Value, String> {
    if command.get("sessionName").is_some() {
        return Err("profile_acquisition_client_route_forbidden".to_string());
    }
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let profile_id = required_command_string(command, "profileId")?;
    let raw_capability = profile_capability_from_command(command)?;
    let profile = snapshot
        .profiles
        .get(profile_id)
        .ok_or_else(|| "profile_acquisition_profile_missing".to_string())?;
    let enrollment = enroll_profile_with_protected_authority(profile, &raw_capability)?;
    let daemon_session_route = protected_profile_daemon_route(&enrollment.principal_id, profile_id);
    if daemon_session_route != daemon_state.session_id {
        return Err("profile_acquisition_daemon_route_mismatch".to_string());
    }
    let idempotency_key = optional_command_string(command, "idempotencyKey")
        .unwrap_or_else(|| format!("profile-acquisition-{}", uuid::Uuid::new_v4()));
    let claim =
        acquire_protected_ephemeral_profile_claim(&ProtectedEphemeralProfileClaimRequest {
            raw_capability: raw_capability.clone(),
            profile_id: profile_id.to_string(),
            idempotency_key: idempotency_key.clone(),
        })?;
    if claim.principal_id != enrollment.principal_id
        || claim.capability_id != enrollment.capability_id
        || claim.capability_revision != enrollment.capability_revision
    {
        return Err("profile_acquisition_protected_identity_mismatch".to_string());
    }

    if let Some(existing) = daemon_state.protected_browser_owner.as_ref() {
        if existing.profile_id == profile_id
            && existing.owner.daemon_session_route == daemon_session_route
            && existing.raw_capability == raw_capability
        {
            return Ok(protected_profile_acquisition_response(
                &claim,
                &existing.owner,
                true,
            ));
        }
    }

    let inspection = inspect_protected_profile_authority(&raw_capability, profile_id)?;
    if inspection.reservation.as_ref().is_some_and(|reservation| {
        reservation.claim_id != claim.claim_id
            || reservation.claim_revision != claim.claim_revision
            || reservation.fencing_token != claim.fencing_token
            || reservation.principal_id != claim.principal_id
            || reservation.capability_id != claim.capability_id
            || reservation.capability_revision != claim.capability_revision
    }) {
        return Err("profile_acquisition_protected_reservation_mismatch".to_string());
    }
    if let Some(observed_owner) = inspection.owner {
        match protected_existing_owner_disposition(
            inspection.holder_observation,
            inspection.physical_occupancy,
            inspection.effect_channel_observation,
            inspection.requester_is_holder,
        ) {
            ProtectedExistingOwnerDisposition::Adopt => {
                let mut adoption_key = format!("{idempotency_key}:browser-adoption");
                let mut adoption_request = ProtectedBrowserAdoptionRequest {
                    raw_capability: raw_capability.clone(),
                    profile_id: profile_id.to_string(),
                    expected_owner_id: observed_owner.owner_id,
                    expected_owner_generation: observed_owner.owner_generation,
                    candidate_daemon_session_route: daemon_session_route.clone(),
                    idempotency_key: adoption_key.clone(),
                };
                let preparation = match prepare_protected_browser_adoption(&adoption_request) {
                    Ok(preparation) => preparation,
                    Err(error)
                        if error
                            == "lease_authority_protocol_browser_adoption_aborted_retry_safe" =>
                    {
                        adoption_key =
                            format!("{adoption_key}:after-abort:{}", uuid::Uuid::new_v4());
                        adoption_request.idempotency_key = adoption_key.clone();
                        prepare_protected_browser_adoption(&adoption_request)?
                    }
                    Err(error) => return Err(error),
                };
                let profile_path = profile.user_data_dir.as_deref().ok_or_else(|| {
                    "profile_acquisition_profile_identity_unavailable".to_string()
                })?;
                adopt_protected_profile_browser(
                    daemon_state,
                    profile_id,
                    std::path::Path::new(profile_path),
                    raw_capability,
                    preparation,
                    &format!("{adoption_key}:complete"),
                )
                .await?;
                let owner = daemon_state
                    .protected_browser_owner
                    .as_ref()
                    .map(|lease| lease.owner.clone())
                    .ok_or_else(|| "profile_acquisition_protected_owner_missing".to_string())?;
                return Ok(protected_profile_acquisition_response(
                    &claim, &owner, false,
                ));
            }
            ProtectedExistingOwnerDisposition::ReconcileThenColdLaunch => {
                reconcile_protected_browser_owner(&ProtectedBrowserOwnerReconciliationRequest {
                    raw_capability: raw_capability.clone(),
                    profile_id: profile_id.to_string(),
                    expected_owner_id: observed_owner.owner_id,
                    expected_owner_generation: observed_owner.owner_generation,
                    idempotency_key: format!("{idempotency_key}:owner-reconcile"),
                })?;
            }
            ProtectedExistingOwnerDisposition::ReconstructCurrentHolder => {
                return Err(
                    "profile_acquisition_protected_holder_reconstruction_required".to_string(),
                );
            }
            ProtectedExistingOwnerDisposition::ExactCurrentConflict => {
                return Err(format!(
                    "profile_acquisition_exact_current_conflict:{}:{}",
                    observed_owner.owner_id, observed_owner.daemon_session_route
                ));
            }
            ProtectedExistingOwnerDisposition::EffectChannelCustodyUnproven => {
                return Err("profile_acquisition_effect_channel_custody_unproven".to_string());
            }
            ProtectedExistingOwnerDisposition::PhysicalOccupancyUncertain => {
                return Err("profile_acquisition_physical_occupancy_uncertain".to_string());
            }
        }
    }

    let operation_idempotency_key = format!("{idempotency_key}:browser-launch");
    let permit = authorize_protected_browser_launch(&ProtectedBrowserLaunchRequest {
        raw_capability: raw_capability.clone(),
        resource: claim.resource.clone(),
        claim_id: claim.claim_id.clone(),
        claim_revision: claim.claim_revision,
        fencing_token: claim.fencing_token,
        audience: format!("daemon-session:{daemon_session_route}"),
        idempotency_key: operation_idempotency_key.clone(),
    })?;
    let intent = ProfileAcquisitionIntent {
        principal_id: enrollment.principal_id,
        profile_id: profile_id.to_string(),
        service_name: optional_command_string(command, "serviceName").unwrap_or_default(),
        agent_name: optional_command_string(command, "agentName").unwrap_or_default(),
        task_name: optional_command_string(command, "taskName").unwrap_or_default(),
        target_service_ids: optional_command_string_array(command, "targetServiceIds")?,
    };
    let profile_path = profile
        .user_data_dir
        .as_deref()
        .ok_or_else(|| "profile_acquisition_profile_identity_unavailable".to_string())?;
    let launch_command =
        protected_profile_acquisition_launch_command(&intent, &daemon_session_route, profile_path);
    auto_launch_protected_profile(
        daemon_state,
        &launch_command,
        ProtectedProfileLaunchContext {
            permit,
            raw_capability,
            profile_id: profile_id.to_string(),
            completion_idempotency_key: format!("{operation_idempotency_key}:complete"),
        },
    )
    .await?;
    let owner = daemon_state
        .protected_browser_owner
        .as_ref()
        .map(|lease| lease.owner.clone())
        .ok_or_else(|| "profile_acquisition_protected_owner_missing".to_string())?;
    Ok(protected_profile_acquisition_response(
        &claim, &owner, false,
    ))
}

#[cfg(target_os = "linux")]
fn protected_profile_acquisition_response(
    claim: &agent_browser_lease_authority::ProtectedEphemeralProfileClaim,
    owner: &agent_browser_lease_authority::ProtectedBrowserOwner,
    replayed: bool,
) -> Value {
    json!({
        "outcome": ProfileAcquisitionOutcome {
            schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
            state: ProfileAcquisitionState::Acquired,
            dominant_blocker: None,
            automatic: true,
            browser_id: Some(service_browser_id(&owner.daemon_session_route)),
            daemon_session_route: Some(owner.daemon_session_route.clone()),
            recovery: None,
            next_action: None,
            evidence: Vec::new(),
        },
        "leaseAuthority": {
            "kind": "protected",
            "claim": {
                "resource": claim.resource,
                "claimId": claim.claim_id,
                "principalId": claim.principal_id,
                "capabilityId": claim.capability_id,
                "capabilityRevision": claim.capability_revision,
                "claimRevision": claim.claim_revision,
                "fencingToken": claim.fencing_token,
                "expiresAt": claim.expires_at,
            },
            "owner": {
                "authorityReceiptId": owner.authority_receipt_id,
                "ownerId": owner.owner_id,
                "ownerGeneration": owner.owner_generation,
                "logicalBrowserId": owner.logical_browser_id,
                "daemonSessionRoute": owner.daemon_session_route,
                "processInstanceDigest": owner.process_instance_digest,
                "processPid": owner.process_pid,
                "revision": owner.revision,
            },
            "replayed": replayed,
        },
    })
}

#[cfg(not(target_os = "linux"))]
async fn acquire_profile_command(
    command: &Value,
    daemon_state: &mut DaemonState,
) -> Result<Value, String> {
    if command.get("sessionName").is_some() {
        return Err("profile_acquisition_client_route_forbidden".to_string());
    }
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let profile_id = required_command_string(command, "profileId")?;
    let raw_capability = profile_capability_from_command(command)?;
    let authority = snapshot
        .authenticate_profile_capability(&raw_capability, Some(profile_id))
        .map_err(|error| format!("profile_acquisition_principal_{}", error.code.as_str()))?;
    let retry_authority = authority.clone();
    let intent = ProfileAcquisitionIntent {
        principal_id: authority.principal_id,
        profile_id: authority.profile_id,
        service_name: optional_command_string(command, "serviceName").unwrap_or_default(),
        agent_name: optional_command_string(command, "agentName").unwrap_or_default(),
        task_name: optional_command_string(command, "taskName").unwrap_or_default(),
        target_service_ids: optional_command_string_array(command, "targetServiceIds")?,
    };
    let retry_daemon_session_route = profile_acquisition_retry_route(&snapshot, &retry_authority)?;
    if retry_daemon_session_route != daemon_state.session_id {
        return Err("profile_acquisition_daemon_route_mismatch".to_string());
    }
    let time = profile_authority_time("profile_acquisition_time_unavailable")?;
    let created_at = profile_time_created(&time);
    let default_expiry = ephemeral_profile_claim_expiry(&created_at)?;
    profile_deadline_admission(
        &time,
        &default_expiry,
        "profile_acquisition_authority_time_invalid",
        "profile_acquisition_time_uncertain",
        "profile_acquisition_time_uncertain",
    )?;
    let expires_at = optional_command_string(command, "expiresAt").unwrap_or(default_expiry);
    profile_deadline_admission(
        &time,
        &expires_at,
        "profile_acquisition_authority_time_invalid",
        "profile_acquisition_plan_expired",
        "profile_acquisition_time_uncertain",
    )?;
    let idempotency_key = optional_command_string(command, "idempotencyKey")
        .unwrap_or_else(|| format!("profile-acquisition-{}", uuid::Uuid::new_v4()));
    let policy = if command
        .get("automaticRecovery")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        AcquisitionRecoveryPolicy::AutoApplyConclusive
    } else {
        AcquisitionRecoveryPolicy::PlanOnly
    };
    let claim_expires_at = ephemeral_profile_claim_expiry(&created_at)?;
    let initial_outcome = plan_profile_acquisition(
        &snapshot,
        intent.clone(),
        &created_at,
        &expires_at,
        &idempotency_key,
        raw_capability.as_bytes(),
    )?;
    if let Some(replayed) = replay_profile_claim_for_intent(
        &repository,
        &raw_capability,
        &intent,
        &created_at,
        &claim_expires_at,
        &idempotency_key,
    )? {
        let lease_effect_authorization = issue_profile_effect_authorization(
            &repository,
            &replayed,
            &retry_daemon_session_route,
            &idempotency_key,
            &raw_capability,
        )?;
        return Ok(profile_acquisition_response(
            initial_outcome,
            Some(replayed),
            lease_effect_authorization,
        ));
    }
    let initial_lease_acquisition = if initial_outcome.state == ProfileAcquisitionState::Acquired {
        Some(acquire_profile_claim_for_intent(
            &repository,
            &raw_capability,
            &intent,
            &created_at,
            &expires_at,
            &claim_expires_at,
            &idempotency_key,
            raw_capability.as_bytes(),
        )?)
    } else {
        None
    };
    if initial_lease_acquisition
        .as_ref()
        .is_some_and(|acquisition| acquisition.claim.is_none())
    {
        return Ok(profile_acquisition_response(
            initial_outcome,
            initial_lease_acquisition,
            None,
        ));
    }
    let lease_acquisition_slot = Arc::new(Mutex::new(initial_lease_acquisition));
    let retry_lease_acquisition_slot = lease_acquisition_slot.clone();
    let retry_capability = raw_capability.clone();
    let retry_created_at = created_at.clone();
    let retry_expires_at = expires_at.clone();
    let retry_claim_expires_at = claim_expires_at.clone();
    let retry_idempotency_key = idempotency_key.clone();
    let retry_repository = repository.clone();
    let response_daemon_session_route = retry_daemon_session_route.clone();
    let coordinated = coordinate_profile_acquisition(
        &repository,
        intent,
        &created_at,
        &expires_at,
        &idempotency_key,
        raw_capability.as_bytes(),
        policy,
        |intent| async move {
            let lease_acquisition = acquire_profile_claim_for_intent(
                &retry_repository,
                &retry_capability,
                &intent,
                &retry_created_at,
                &retry_expires_at,
                &retry_claim_expires_at,
                &retry_idempotency_key,
                retry_capability.as_bytes(),
            )?;
            let lease_effect_authorization = issue_profile_effect_authorization(
                &retry_repository,
                &lease_acquisition,
                &retry_daemon_session_route,
                &retry_idempotency_key,
                &retry_capability,
            )?;
            *retry_lease_acquisition_slot
                .lock()
                .map_err(|_| "profile_acquisition_claim_slot_poisoned".to_string())? =
                Some(lease_acquisition);
            let lease_effect_authorization = lease_effect_authorization.ok_or_else(|| {
                "profile_acquisition_idempotency_replay_without_active_claim".to_string()
            })?;
            let retry_command = profile_acquisition_retry_command_with_claim(
                &intent,
                &retry_daemon_session_route,
                Some(&lease_effect_authorization),
            );
            auto_launch(daemon_state, &retry_command).await?;
            bind_acquired_profile_principal(
                &retry_repository,
                &retry_authority,
                &retry_daemon_session_route,
            )?;
            if daemon_state.browser.is_none() {
                return Err("profile_acquisition_retry_missing_browser".to_string());
            }
            Ok(ProfileAcquisitionRetryResult {
                browser_id: service_browser_id(&retry_daemon_session_route),
                daemon_session_route: retry_daemon_session_route,
            })
        },
    )
    .await;
    let lease_acquisition = lease_acquisition_slot
        .lock()
        .map_err(|_| "profile_acquisition_claim_slot_poisoned".to_string())?
        .clone();
    match coordinated {
        Ok(outcome) => {
            let lease_effect_authorization = lease_acquisition
                .as_ref()
                .map(|acquisition| {
                    issue_profile_effect_authorization(
                        &repository,
                        acquisition,
                        &response_daemon_session_route,
                        &idempotency_key,
                        &raw_capability,
                    )
                })
                .transpose()?
                .flatten();
            Ok(profile_acquisition_response(
                outcome,
                lease_acquisition,
                lease_effect_authorization,
            ))
        }
        Err(error) if error == "profile_acquisition_idempotency_replay_without_active_claim" => Ok(
            profile_acquisition_response(initial_outcome, lease_acquisition, None),
        ),
        Err(error) => Err(error),
    }
}

fn profile_acquisition_response(
    outcome: ProfileAcquisitionOutcome,
    lease_acquisition: Option<LeaseClaimAcquisitionOutcome>,
    lease_effect_authorization: Option<LeaseEffectAuthorization>,
) -> Value {
    let Some(lease_acquisition) = lease_acquisition else {
        return json!({ "outcome": outcome });
    };
    let Some(lease_claim) = lease_acquisition.claim else {
        return json!({
            "outcome": blocked_outcome_with_recourse(
                "idempotency_replay_without_active_claim",
                true,
                "The original acquisition claim is terminal; replay cannot grant new authority.",
                "start_new_profile_acquisition_with_new_idempotency_key",
                Vec::new(),
            ),
            "leaseAcquisitionReceipt": lease_acquisition.receipt,
            "leaseAcquisitionReplayed": true,
        });
    };
    if outcome.state != ProfileAcquisitionState::Acquired {
        return json!({
            "outcome": outcome,
            "leaseAcquisitionReceipt": lease_acquisition.receipt,
            "leaseAcquisitionReplayed": lease_acquisition.replayed,
        });
    }
    let Some(lease_effect_authorization) = lease_effect_authorization else {
        return json!({
            "outcome": blocked_outcome_with_recourse(
                "effect_authorization_unavailable",
                true,
                "The claim exists but no authenticated effect proof could be issued.",
                "refresh_profile_acquisition",
                Vec::new(),
            ),
            "leaseAcquisitionReceipt": lease_acquisition.receipt,
            "leaseAcquisitionReplayed": lease_acquisition.replayed,
        });
    };
    json!({
        "outcome": outcome,
        "leaseClaim": lease_claim,
        "leaseEffectAuthorization": lease_effect_authorization,
        "leaseAcquisitionReceipt": lease_acquisition.receipt,
        "leaseAcquisitionReplayed": lease_acquisition.replayed,
    })
}

fn issue_profile_effect_authorization<R: ServiceStateRepository>(
    repository: &R,
    acquisition: &LeaseClaimAcquisitionOutcome,
    daemon_session_route: &str,
    operation_idempotency_key: &str,
    raw_capability: &str,
) -> Result<Option<LeaseEffectAuthorization>, String> {
    let Some(claim) = acquisition.claim.as_ref() else {
        return Ok(None);
    };
    let state = repository.load_snapshot()?;
    let time = profile_authority_time("lease_authority_time_unavailable")?;
    let created = profile_time_created(&time);
    let issued = chrono::DateTime::parse_from_rfc3339(&created)
        .map_err(|_| "lease_authority_time_invalid".to_string())?;
    let claim_expires_at = chrono::DateTime::parse_from_rfc3339(claim.expires_at())
        .map_err(|_| "lease_authority_claim_expiry_invalid".to_string())?;
    let authorization_expires_at =
        std::cmp::min(issued + chrono::Duration::minutes(2), claim_expires_at)
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let issued_at = profile_deadline_admission(
        &time,
        &authorization_expires_at,
        "lease_authority_claim_expiry_invalid",
        "lease_authority_claim_expired",
        "lease_authority_time_uncertain",
    )?;
    let intent = agent_browser_lease_authority::LeaseEffectIntent {
        action_class: "browser_launch".to_string(),
        audience: daemon_session_route.to_string(),
        operation_idempotency_key: operation_idempotency_key.to_string(),
        executor_identity_digest: None,
        issued_at,
        authorization_expires_at,
    };
    issue_lease_effect_authorization_for_state(&state, claim, &intent, raw_capability.as_bytes())
        .map(Some)
}

fn ephemeral_profile_claim_expiry(now: &str) -> Result<String, String> {
    chrono::DateTime::parse_from_rfc3339(now)
        .map(|now| {
            (now + chrono::Duration::minutes(5))
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .map_err(|_| "profile_acquisition_authority_time_invalid".to_string())
}

/// Sample the supported authority before entering any Service State writer.
/// The response bounds qualify admission, not delivery or completion time.
fn profile_authority_time(code: &str) -> Result<crate::connection::stable_time::Stamp, String> {
    crate::connection::stable_time::authority_now().map_err(|cause| {
        format!("{code}: cause={cause}; inspect the original plan/receipt and repair the supported time client; independent diagnosis remains available")
    })
}

fn profile_time_created(time: &crate::connection::stable_time::Stamp) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(time.earliest_utc_ns).to_rfc3339()
}

/// A straddling interval is unknown, never proof that a sealed plan expired.
fn profile_deadline_admission(
    time: &crate::connection::stable_time::Stamp,
    expires_at: &str,
    invalid: &str,
    expired: &str,
    uncertain: &str,
) -> Result<String, String> {
    let expires =
        chrono::DateTime::parse_from_rfc3339(expires_at).map_err(|_| invalid.to_string())?;
    let earliest = chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(time.earliest_utc_ns);
    let latest = chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(time.latest_utc_ns);
    if earliest >= expires {
        return Err(expired.to_string());
    }
    if latest >= expires {
        return Err(uncertain.to_string());
    }
    Ok(latest.to_rfc3339())
}

fn plan_profile_recovery_command(command: &Value) -> Result<Value, String> {
    let state = load_service_state_for_maintenance(command)?;
    let profile_id = required_command_string(command, "profileId")?;
    let raw_capability = profile_capability_from_command(command)?;
    let authority = state
        .authenticate_profile_capability(&raw_capability, Some(profile_id))
        .map_err(|error| format!("profile_recovery_principal_{}", error.code.as_str()))?;
    let intent = ProfileAcquisitionIntent {
        principal_id: authority.principal_id,
        profile_id: authority.profile_id,
        service_name: optional_command_string(command, "serviceName").unwrap_or_default(),
        agent_name: optional_command_string(command, "agentName").unwrap_or_default(),
        task_name: optional_command_string(command, "taskName").unwrap_or_default(),
        target_service_ids: optional_command_string_array(command, "targetServiceIds")?,
    };
    let time = profile_authority_time("profile_recovery_time_unavailable")?;
    let created_at = profile_time_created(&time);
    let expires_at = optional_command_string(command, "expiresAt")
        .map(Ok)
        .unwrap_or_else(|| {
            chrono::DateTime::parse_from_rfc3339(&created_at)
                .map(|created| {
                    (created + chrono::Duration::minutes(5))
                        .with_timezone(&chrono::Utc)
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                })
                .map_err(|_| "profile_recovery_now_invalid".to_string())
        })?;
    profile_deadline_admission(
        &time,
        &expires_at,
        "profile_recovery_expiry_invalid",
        "profile_recovery_plan_expired",
        "profile_recovery_time_uncertain",
    )?;
    let idempotency_key = optional_command_string(command, "idempotencyKey")
        .unwrap_or_else(|| format!("profile-recovery-{}", uuid::Uuid::new_v4()));
    let outcome = plan_terminal_owner_recovery(
        &state,
        intent,
        &created_at,
        &expires_at,
        &idempotency_key,
        raw_capability.as_bytes(),
    )?;
    Ok(json!({
        "outcome": outcome,
        "trace": profile_lifecycle_trace(command, profile_id),
    }))
}

fn status_profile_recovery_command(command: &Value) -> Result<Value, String> {
    let recovery_id = required_command_string(command, "recoveryId")?;
    let raw_capability = profile_capability_from_command(command)?;
    let repository = LockedServiceStateRepository::default_json()?;
    let state = repository.load_snapshot()?;
    let receipt = state.profile_recovery_receipt(recovery_id).cloned();
    let Some(receipt) = receipt else {
        return Ok(json!({
            "recoveryId": recovery_id,
            "state": "not_found",
            "receipt": null,
        }));
    };
    let authority = state
        .authenticate_profile_capability(&raw_capability, Some(&receipt.profile_id))
        .map_err(|error| format!("profile_recovery_principal_{}", error.code.as_str()))?;
    if authority.principal_id != receipt.principal_id {
        return Err("profile_recovery_principal_mismatch".to_string());
    }
    Ok(json!({
        "recoveryId": recovery_id,
        "state": receipt.terminal_result,
        "receipt": receipt,
    }))
}

fn retire_exact_recovery_owner_binding(
    binding: &mut Option<crate::runtime_owner_transfer::RuntimeOwnerBinding>,
    identities: &RecoveryIdentityJoins,
) -> Result<(), String> {
    let Some(current) = binding.as_ref() else {
        return Ok(());
    };
    let claim = &current.claim;
    if claim.owner_id != identities.lifecycle_owner_id
        || claim.profile_identity_digest != identities.profile_identity_digest
        || claim.owner_generation != identities.lifecycle_owner_generation
        || claim.logical_browser_id != identities.durable_browser_id
        || claim.daemon_session_route != identities.daemon_session_route
    {
        return Err("profile_recovery_daemon_owner_binding_mismatch".to_string());
    }
    *binding = None;
    Ok(())
}

async fn apply_profile_recovery_command(
    command: &Value,
    daemon_state: &mut DaemonState,
) -> Result<Value, String> {
    let plan = recovery_plan_from_command(command)?;
    if optional_command_string(command, "profileId")
        .is_some_and(|profile_id| profile_id != plan.identities.profile_id)
    {
        return Err("profile_recovery_profile_mismatch".to_string());
    }
    let raw_capability = profile_capability_from_command(command)?;
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let authority = snapshot
        .authenticate_profile_capability(&raw_capability, Some(&plan.identities.profile_id))
        .map_err(|error| format!("profile_recovery_principal_{}", error.code.as_str()))?;
    if authority.principal_id != plan.identities.principal_id
        || authority.principal_id != plan.original_intent.principal_id
    {
        return Err("profile_recovery_principal_mismatch".to_string());
    }
    verify_plan_integrity(&plan, raw_capability.as_bytes())?;
    if let Some(receipt) = snapshot
        .replay_profile_recovery(profile_recovery_receipt_identity(&plan))
        .map_err(profile_recovery_receipt_replay_error)?
    {
        let outcome = replay_outcome(receipt);
        return Ok(json!({
            "outcome":outcome.acquisition,"receipt":outcome.receipt,"replayed":true,
            "trace":profile_lifecycle_trace(command, &plan.identities.profile_id),
        }));
    }
    if daemon_state.session_id != plan.identities.daemon_session_route {
        return Err("profile_recovery_daemon_route_mismatch".to_string());
    }
    if daemon_state.browser.is_some() {
        return Err("profile_recovery_daemon_route_not_empty".to_string());
    }
    let profile_path = snapshot
        .profiles
        .get(&plan.identities.profile_id)
        .and_then(|profile| profile.user_data_dir.clone())
        .ok_or_else(|| "profile_recovery_profile_identity_unavailable".to_string())?;
    let time = profile_authority_time("profile_recovery_time_unavailable")?;
    let now = profile_deadline_admission(
        &time,
        &plan.expires_at,
        "profile_recovery_expiry_invalid",
        "profile_recovery_plan_expired",
        "profile_recovery_time_uncertain",
    )?;
    let recovery_identities = plan.identities.clone();
    let recovery_repository = repository.clone();
    let recovery_authority = authority.clone();
    let outcome = apply_terminal_owner_recovery(
        &repository,
        &plan,
        &now,
        raw_capability.as_bytes(),
        |intent| async move {
            retire_exact_recovery_owner_binding(
                &mut daemon_state.runtime_owner_binding,
                &recovery_identities,
            )?;
            let retry_command = profile_acquisition_recovery_launch_command(
                &intent,
                &daemon_state.session_id,
                &profile_path,
            );
            auto_launch(daemon_state, &retry_command).await?;
            bind_acquired_profile_principal(
                &recovery_repository,
                &recovery_authority,
                &daemon_state.session_id,
            )?;
            if daemon_state.browser.is_none() {
                return Err("profile_recovery_acquisition_retry_missing_browser".to_string());
            }
            Ok(ProfileAcquisitionRetryResult {
                browser_id: service_browser_id(&daemon_state.session_id),
                daemon_session_route: daemon_state.session_id.clone(),
            })
        },
    )
    .await?;
    Ok(json!({
        "outcome": outcome.acquisition,
        "receipt": outcome.receipt,
        "replayed": outcome.replayed,
        "trace": profile_lifecycle_trace(command, &plan.identities.profile_id),
    }))
}

fn plan_profile_reset_command(command: &Value) -> Result<Value, String> {
    let state = load_service_state_for_maintenance(command)?;
    let profile_id = required_command_string(command, "profileId")?;
    let raw_capability = profile_capability_from_command(command)?;
    let authority = state
        .authenticate_profile_capability(&raw_capability, Some(profile_id))
        .map_err(|error| format!("profile_reset_principal_{}", error.code.as_str()))?;
    let scope = profile_reset_scope(command)?;
    if scope == ProfileResetScope::ProfileData {
        return Ok(json!({
            "state": "unavailable",
            "scope": scope,
            "reason": "profile_data_reset_requires_supported_restore",
            "effects": [],
            "preservedData": ["profile_directory", "cookies", "credentials", "extensions", "authenticated_site_state"],
            "trace": profile_lifecycle_trace(command, profile_id),
        }));
    }
    let time = profile_authority_time("profile_reset_time_unavailable")?;
    let created_at = profile_time_created(&time);
    let expires_at = optional_command_string(command, "expiresAt")
        .map(Ok)
        .unwrap_or_else(|| profile_reset_default_expiry(&created_at))?;
    profile_deadline_admission(
        &time,
        &expires_at,
        "profile_reset_expiry_invalid",
        "profile_reset_plan_expired",
        "profile_reset_time_uncertain",
    )?;
    let idempotency_key = optional_command_string(command, "idempotencyKey")
        .unwrap_or_else(|| format!("profile-reset-{}", uuid::Uuid::new_v4()));
    let plan = plan_profile_reset(
        &state,
        &authority,
        scope,
        optional_command_string(command, "targetServiceId"),
        &created_at,
        &expires_at,
        &idempotency_key,
        raw_capability.as_bytes(),
    )?;
    Ok(json!({
        "state": "reset_available",
        "trace": profile_lifecycle_trace(command, profile_id),
        "plan": plan,
    }))
}

fn apply_profile_reset_command(command: &Value) -> Result<Value, String> {
    let plan = profile_reset_plan_from_command(command)?;
    if optional_command_string(command, "profileId")
        .is_some_and(|profile_id| profile_id != plan.profile_id)
    {
        return Err("profile_reset_profile_mismatch".to_string());
    }
    let raw_capability = profile_capability_from_command(command)?;
    let repository = LockedServiceStateRepository::default_json()?;
    let snapshot = repository.load_snapshot()?;
    let authority = snapshot
        .authenticate_profile_capability(&raw_capability, Some(&plan.profile_id))
        .map_err(|error| format!("profile_reset_principal_{}", error.code.as_str()))?;
    if authority.principal_id != plan.principal_id {
        return Err("profile_reset_principal_mismatch".to_string());
    }
    verify_profile_reset_plan(&plan, raw_capability.as_bytes())?;
    let original = snapshot
        .replay_profile_reset(profile_reset_receipt_identity(&plan))
        .map_err(profile_reset_receipt_replay_error)?;
    let (receipt, replayed) = if let Some(receipt) = original {
        (receipt, true)
    } else {
        let time = profile_authority_time("profile_reset_time_unavailable")?;
        let now = profile_deadline_admission(
            &time,
            &plan.expires_at,
            "profile_reset_expiry_invalid",
            "profile_reset_plan_expired",
            "profile_reset_time_uncertain",
        )?;
        apply_profile_reset(&repository, &plan, &now, raw_capability.as_bytes())?
    };
    Ok(json!({
        "receipt": receipt,
        "replayed": replayed,
        "trace": profile_lifecycle_trace(command, &plan.profile_id),
    }))
}

fn profile_reset_default_expiry(created_at: &str) -> Result<String, String> {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .map(|created| {
            (created + chrono::Duration::minutes(5))
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        })
        .map_err(|_| "profile_reset_now_invalid".to_string())
}

fn profile_reset_scope(command: &Value) -> Result<ProfileResetScope, String> {
    match required_command_string(command, "scope")? {
        "runtime" => Ok(ProfileResetScope::Runtime),
        "authentication" => Ok(ProfileResetScope::Authentication),
        "profile-data" | "profile_data" => Ok(ProfileResetScope::ProfileData),
        _ => Err("profile_reset_scope_invalid".to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_profile_reset(
    state: &ServiceState,
    authority: &AuthenticatedServicePrincipal,
    scope: ProfileResetScope,
    target_service_id: Option<String>,
    created_at: &str,
    expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
) -> Result<ProfileResetPlan, String> {
    if seal_key.len() < 32 || idempotency_key.trim().is_empty() {
        return Err("profile_reset_plan_invalid".to_string());
    }
    let profile = state
        .profiles
        .get(&authority.profile_id)
        .ok_or_else(|| "profile_reset_profile_missing".to_string())?;
    let profile_identity_digest = recovery_profile_identity_digest(profile)?;
    let (owner_id, owner_generation, browser_id, evidence_digest, proposed_effects) = match scope {
        ProfileResetScope::Runtime => {
            let owner = state
                .runtime_owner_registry
                .owner(&profile_identity_digest)
                .ok_or_else(|| "profile_reset_runtime_owner_missing".to_string())?;
            validate_runtime_reset_owner(state, profile, owner)?;
            (
                Some(owner.owner_id.clone()),
                Some(owner.owner_generation),
                Some(owner.browser_id.clone()),
                runtime_reset_evidence_digest(state, owner)?,
                vec![
                    "retire_exact_service_owned_runtime_bindings".to_string(),
                    "clear_only_proven_stale_chrome_locks".to_string(),
                    "leave_profile_stopped_and_launchable".to_string(),
                ],
            )
        }
        ProfileResetScope::Authentication => {
            let target = target_service_id
                .as_deref()
                .ok_or_else(|| "profile_reset_target_service_id_required".to_string())?;
            if !profile
                .target_service_ids
                .iter()
                .any(|value| value == target)
                && !profile
                    .authenticated_service_ids
                    .iter()
                    .any(|value| value == target)
                && !profile
                    .target_readiness
                    .iter()
                    .any(|row| row.target_service_id == target)
            {
                return Err("profile_reset_target_service_unknown".to_string());
            }
            (
                None,
                None,
                None,
                digest_json(&(
                    profile,
                    state
                        .profile_seeding_handoffs
                        .get(&profile_seeding_handoff_id(&profile.id, target)),
                ))?,
                vec![
                    "remove_selected_target_authentication_evidence".to_string(),
                    "start_selected_target_manual_seeding".to_string(),
                ],
            )
        }
        ProfileResetScope::ProfileData => {
            return Err("profile_data_reset_requires_supported_restore".to_string())
        }
    };
    let idempotency_key_digest = digest_text(idempotency_key);
    let reset_id = digest_json(&(
        "profile-reset",
        &profile_identity_digest,
        scope,
        target_service_id.as_deref(),
        &idempotency_key_digest,
    ))?;
    let producer_build_identity = crate::native::service_failure_journal::current_build_identity();
    let plan_id = digest_json(&(
        PROFILE_RESET_PLAN_SCHEMA_V1,
        &reset_id,
        state.state_revision(),
        state.runtime_owner_registry.revision(),
        &authority.principal_id,
        &authority.profile_id,
        &profile_identity_digest,
        scope,
        target_service_id.as_deref(),
        owner_id.as_deref(),
        owner_generation,
        browser_id.as_deref(),
        &evidence_digest,
        &proposed_effects,
        (&producer_build_identity, created_at, expires_at),
    ))?;
    let mut plan = ProfileResetPlan {
        schema_version: PROFILE_RESET_PLAN_SCHEMA_V1.to_string(),
        plan_id,
        reset_id,
        created_at: created_at.to_string(),
        expires_at: expires_at.to_string(),
        idempotency_key_digest,
        service_state_revision: state.state_revision(),
        runtime_owner_revision: state.runtime_owner_registry.revision(),
        producer_build_identity,
        principal_id: authority.principal_id.clone(),
        profile_id: authority.profile_id.clone(),
        profile_identity_digest,
        scope,
        target_service_id,
        owner_id,
        owner_generation,
        browser_id,
        evidence_digest,
        proposed_effects,
        preserved_data: vec![
            "profile_directory".to_string(),
            "cookies".to_string(),
            "credentials".to_string(),
            "extensions".to_string(),
        ],
        integrity_seal: String::new(),
    };
    plan.integrity_seal = seal_profile_reset_plan(&plan, seal_key)?;
    Ok(plan)
}

fn validate_runtime_reset_owner(
    state: &ServiceState,
    profile: &BrowserProfile,
    owner: &crate::runtime_owner_transfer::ProfileOwner,
) -> Result<(), String> {
    let lifecycle = state
        .runtime_owner_registry
        .lifecycle_records()
        .get(&owner.browser_id)
        .ok_or_else(|| "profile_reset_runtime_lifecycle_missing".to_string())?;
    let browser_inert = state
        .browsers
        .get(&owner.browser_id)
        .is_none_or(|browser| browser.pid.is_none());
    let exact = owner.profile_identity_digest == recovery_profile_identity_digest(profile)?
        && owner.pending_transfer.is_none()
        && lifecycle.profile_identity_digest == owner.profile_identity_digest
        && lifecycle.owner_generation == owner.owner_generation
        && terminal_process_absence_evidence(lifecycle)
        && browser_inert
        && !state
            .browser_process_identities
            .contains_key(&owner.browser_id)
        && preserving_profile_lock_evidence(profile).is_some();
    if !exact {
        return Err("profile_reset_runtime_custody_ambiguous".to_string());
    }
    Ok(())
}

fn runtime_reset_evidence_digest(
    state: &ServiceState,
    owner: &crate::runtime_owner_transfer::ProfileOwner,
) -> Result<String, String> {
    let sessions = state
        .sessions
        .values()
        .filter(|session| session.browser_ids.iter().any(|id| id == &owner.browser_id))
        .collect::<Vec<_>>();
    let tabs = state
        .tabs
        .values()
        .filter(|tab| tab.browser_id == owner.browser_id)
        .collect::<Vec<_>>();
    digest_json(&(
        owner,
        state
            .runtime_owner_registry
            .lifecycle_records()
            .get(&owner.browser_id),
        state.browsers.get(&owner.browser_id),
        state.browser_process_identities.get(&owner.browser_id),
        sessions,
        tabs,
    ))
}

fn apply_profile_reset(
    repository: &impl ServiceStateRepository,
    plan: &ProfileResetPlan,
    now: &str,
    seal_key: &[u8],
) -> Result<(ProfileResetReceipt, bool), String> {
    verify_profile_reset_plan(plan, seal_key)?;
    let snapshot = repository.load_snapshot()?;
    if let Some(receipt) = snapshot
        .replay_profile_reset(profile_reset_receipt_identity(plan))
        .map_err(profile_reset_receipt_replay_error)?
    {
        return Ok((receipt, true));
    }
    validate_profile_reset_preconditions(&snapshot, plan, now)?;
    repository.mutate(|state| {
        if let Some(receipt) = state
            .replay_profile_reset(profile_reset_receipt_identity(plan))
            .map_err(profile_reset_receipt_replay_error)?
        {
            return Ok((receipt, true));
        }
        validate_profile_reset_preconditions(state, plan, now)?;
        let seeding_handoff = match plan.scope {
            ProfileResetScope::Runtime => {
                apply_runtime_reset_state(state, plan)?;
                None
            }
            ProfileResetScope::Authentication => {
                Some(apply_authentication_reset_state(state, plan, now)?)
            }
            ProfileResetScope::ProfileData => {
                return Err("profile_data_reset_requires_supported_restore".to_string())
            }
        };
        let receipt = ProfileResetReceipt {
            schema_version: PROFILE_RESET_RECEIPT_SCHEMA_V1.to_string(),
            reset_id: plan.reset_id.clone(),
            plan_id: plan.plan_id.clone(),
            principal_id: plan.principal_id.clone(),
            profile_id: plan.profile_id.clone(),
            producer_build_identity: plan.producer_build_identity.clone(),
            scope: plan.scope,
            target_service_id: plan.target_service_id.clone(),
            terminal_result: "applied".to_string(),
            applied_at: now.to_string(),
            final_state_revision: state.state_revision(),
            browser_cookies_erased: false,
            seeding_handoff,
        };
        state.record_profile_reset(receipt.clone());
        Ok((receipt, false))
    })
}

fn validate_profile_reset_preconditions(
    state: &ServiceState,
    plan: &ProfileResetPlan,
    now: &str,
) -> Result<(), String> {
    let now = chrono::DateTime::parse_from_rfc3339(now)
        .map_err(|_| "profile_reset_now_invalid".to_string())?;
    let expires_at = chrono::DateTime::parse_from_rfc3339(&plan.expires_at)
        .map_err(|_| "profile_reset_expiry_invalid".to_string())?;
    if now >= expires_at {
        return Err("profile_reset_plan_expired".to_string());
    }
    if state.runtime_owner_registry.revision() != plan.runtime_owner_revision {
        return Err("profile_reset_plan_stale".to_string());
    }
    let profile = state
        .profiles
        .get(&plan.profile_id)
        .ok_or_else(|| "profile_reset_plan_stale".to_string())?;
    if recovery_profile_identity_digest(profile).ok().as_deref()
        != Some(plan.profile_identity_digest.as_str())
    {
        return Err("profile_reset_plan_stale".to_string());
    }
    let current_evidence = match plan.scope {
        ProfileResetScope::Runtime => {
            let owner = state
                .runtime_owner_registry
                .owner(&plan.profile_identity_digest)
                .ok_or_else(|| "profile_reset_plan_stale".to_string())?;
            if plan.owner_id.as_deref() != Some(owner.owner_id.as_str())
                || plan.owner_generation != Some(owner.owner_generation)
                || plan.browser_id.as_deref() != Some(owner.browser_id.as_str())
            {
                return Err("profile_reset_plan_stale".to_string());
            }
            validate_runtime_reset_owner(state, profile, owner)
                .map_err(|_| "profile_reset_plan_stale".to_string())?;
            runtime_reset_evidence_digest(state, owner)?
        }
        ProfileResetScope::Authentication => digest_json(&(
            profile,
            state
                .profile_seeding_handoffs
                .get(&profile_seeding_handoff_id(
                    &profile.id,
                    plan.target_service_id
                        .as_deref()
                        .ok_or_else(|| "profile_reset_plan_invalid".to_string())?,
                )),
        ))?,
        ProfileResetScope::ProfileData => {
            return Err("profile_data_reset_requires_supported_restore".to_string())
        }
    };
    if current_evidence != plan.evidence_digest {
        return Err("profile_reset_plan_stale".to_string());
    }
    Ok(())
}

fn apply_runtime_reset_state(
    state: &mut ServiceState,
    plan: &ProfileResetPlan,
) -> Result<(), String> {
    let browser_id = plan
        .browser_id
        .as_deref()
        .ok_or_else(|| "profile_reset_plan_invalid".to_string())?;
    let profile = state
        .profiles
        .get(&plan.profile_id)
        .cloned()
        .ok_or_else(|| "profile_reset_plan_stale".to_string())?;
    if !state
        .runtime_owner_registry
        .owners()
        .contains_key(&plan.profile_identity_digest)
        || !state
            .runtime_owner_registry
            .lifecycle_records()
            .contains_key(browser_id)
    {
        return Err("profile_reset_plan_stale".to_string());
    }
    clear_proven_stale_profile_locks(&profile)?;
    let affected_session_ids = state
        .sessions
        .values()
        .filter(|session| session.browser_ids.iter().any(|id| id == browser_id))
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let removed_tab_ids = state
        .tabs
        .values()
        .filter(|tab| tab.browser_id == browser_id)
        .map(|tab| tab.id.clone())
        .collect::<Vec<_>>();
    state.tabs.retain(|_, tab| tab.browser_id != browser_id);
    for session in state.sessions.values_mut() {
        session.browser_ids.retain(|id| id != browser_id);
        session.tab_ids.retain(|id| !removed_tab_ids.contains(id));
    }
    state.sessions.retain(|id, session| {
        !affected_session_ids.contains(id) || !session.browser_ids.is_empty()
    });
    state.browsers.remove(browser_id);
    state.browser_process_identities.remove(browser_id);
    state
        .runtime_owner_registry
        .apply_runtime_reset_terminalization(&plan.profile_identity_digest, browser_id);
    Ok(())
}

fn clear_proven_stale_profile_locks(profile: &BrowserProfile) -> Result<(), String> {
    let evidence = preserving_profile_lock_evidence(profile)
        .ok_or_else(|| "profile_reset_runtime_lock_custody_ambiguous".to_string())?;
    if evidence == "profile_repair_profile_locks_absent" {
        return Ok(());
    }
    let profile_root = std::path::Path::new(
        profile
            .user_data_dir
            .as_deref()
            .ok_or_else(|| "profile_reset_profile_identity_unavailable".to_string())?,
    );
    for name in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        match fs::remove_file(profile_root.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "profile_reset_stale_lock_cleanup_failed:{name}:{error}"
                ))
            }
        }
    }
    Ok(())
}

fn apply_authentication_reset_state(
    state: &mut ServiceState,
    plan: &ProfileResetPlan,
    now: &str,
) -> Result<Value, String> {
    let target = plan
        .target_service_id
        .as_deref()
        .ok_or_else(|| "profile_reset_target_service_id_required".to_string())?;
    let profile = state
        .profiles
        .get_mut(&plan.profile_id)
        .ok_or_else(|| "profile_reset_plan_stale".to_string())?;
    profile
        .authenticated_service_ids
        .retain(|service_id| service_id != target);
    let row = profile
        .target_readiness
        .iter_mut()
        .find(|row| row.target_service_id == target)
        .ok_or_else(|| "profile_reset_target_service_unknown".to_string())?;
    row.state = ProfileReadinessState::NeedsManualSeeding;
    row.manual_seeding_required = true;
    row.evidence = "authentication_evidence_reset".to_string();
    row.recommended_action =
        "launch_detached_runtime_login_complete_signin_close_then_relaunch_attachable".to_string();
    row.seeding_mode = ProfileSeedingMode::DetachedHeadedNoCdp;
    row.cdp_attachment_allowed_during_seeding = false;
    row.last_verified_at = None;
    row.freshness_expires_at = None;
    let id = profile_seeding_handoff_id(&plan.profile_id, target);
    state.profile_seeding_handoffs.insert(
        id.clone(),
        ProfileSeedingHandoffRecord {
            id,
            profile_id: plan.profile_id.clone(),
            target_service_id: target.to_string(),
            state: ProfileSeedingHandoffState::NeedsManualSeeding,
            updated_at: Some(now.to_string()),
            actor: Some(plan.principal_id.clone()),
            note: Some(
                "Authentication evidence reset; browser cookies were not erased.".to_string(),
            ),
            ..ProfileSeedingHandoffRecord::default()
        },
    );
    service_profile_seeding_handoff(state, &plan.profile_id, Some(target))
}

fn verify_profile_reset_plan(plan: &ProfileResetPlan, seal_key: &[u8]) -> Result<(), String> {
    if plan.schema_version != PROFILE_RESET_PLAN_SCHEMA_V1
        || plan.plan_id != profile_reset_plan_id(plan)?
        || plan.integrity_seal != seal_profile_reset_plan(plan, seal_key)?
    {
        return Err("profile_reset_plan_integrity_mismatch".to_string());
    }
    Ok(())
}

fn profile_reset_plan_id(plan: &ProfileResetPlan) -> Result<String, String> {
    digest_json(&(
        PROFILE_RESET_PLAN_SCHEMA_V1,
        &plan.reset_id,
        plan.service_state_revision,
        plan.runtime_owner_revision,
        &plan.principal_id,
        &plan.profile_id,
        &plan.profile_identity_digest,
        plan.scope,
        plan.target_service_id.as_deref(),
        plan.owner_id.as_deref(),
        plan.owner_generation,
        plan.browser_id.as_deref(),
        &plan.evidence_digest,
        &plan.proposed_effects,
        (
            &plan.producer_build_identity,
            plan.created_at.as_str(),
            plan.expires_at.as_str(),
        ),
    ))
}

fn seal_profile_reset_plan(plan: &ProfileResetPlan, seal_key: &[u8]) -> Result<String, String> {
    if seal_key.len() < 32 {
        return Err("profile_reset_plan_invalid".to_string());
    }
    let mut projection = serde_json::to_value(plan)
        .map_err(|error| format!("profile_reset_contract_encode_failed:{error}"))?;
    projection["integritySeal"] = Value::String(String::new());
    let encoded = serde_json::to_vec(&projection)
        .map_err(|error| format!("profile_reset_contract_encode_failed:{error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"agent-browser.profile-reset-seal.v1\0");
    hasher.update(seal_key);
    hasher.update(b"\0");
    hasher.update(encoded);
    hasher.update(b"\0");
    hasher.update(seal_key);
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

fn profile_reset_receipt_identity(plan: &ProfileResetPlan) -> ProfileResetReceiptIdentity<'_> {
    ProfileResetReceiptIdentity {
        reset_id: &plan.reset_id,
        plan_id: &plan.plan_id,
        principal_id: &plan.principal_id,
        profile_id: &plan.profile_id,
        producer_build_identity: &plan.producer_build_identity,
        scope: plan.scope,
        target_service_id: plan.target_service_id.as_deref(),
    }
}

fn profile_reset_plan_from_command(command: &Value) -> Result<ProfileResetPlan, String> {
    if let Some(plan) = command.get("plan") {
        return serde_json::from_value(plan.clone())
            .map_err(|error| format!("profile_reset_plan_invalid:{error}"));
    }
    let path = absolute_command_path(command, "planFile")?;
    let encoded = fs::read(&path).map_err(|error| {
        format!(
            "Failed to read profile reset plan {}: {error}",
            path.display()
        )
    })?;
    serde_json::from_slice(&encoded).map_err(|error| format!("profile_reset_plan_invalid:{error}"))
}

fn recovery_plan_from_command(command: &Value) -> Result<RecoveryPlan, String> {
    if let Some(plan) = command.get("plan") {
        return serde_json::from_value(plan.clone())
            .map_err(|error| format!("profile_recovery_plan_invalid:{error}"));
    }
    let path = absolute_command_path(command, "planFile")?;
    let encoded = fs::read(&path)
        .map_err(|error| format!("Failed to read recovery plan {}: {error}", path.display()))?;
    serde_json::from_slice(&encoded)
        .map_err(|error| format!("profile_recovery_plan_invalid:{error}"))
}

fn profile_capability_from_command(command: &Value) -> Result<String, String> {
    if let Some(capability) = optional_command_string(command, "profileCapability") {
        return Ok(capability);
    }
    let path = absolute_command_path(command, "profileCapabilityFile")?;
    fs::read_to_string(&path)
        .map(|value| value.trim().to_string())
        .map_err(|error| {
            format!(
                "Failed to read profile capability {}: {error}",
                path.display()
            )
        })
}

fn absolute_command_path(command: &Value, field: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(required_command_string(command, field)?);
    if !path.is_absolute() {
        return Err(match field {
            "planFile" => "profile_recovery_plan_file_must_be_absolute",
            "profileCapabilityFile" => "profile_recovery_profile_capability_file_must_be_absolute",
            _ => "profile_recovery_argument_must_be_absolute",
        }
        .to_string());
    }
    Ok(path)
}

fn required_command_string<'a>(command: &'a Value, field: &str) -> Result<&'a str, String> {
    command
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            match field {
                "action" => "profile_recovery_action_required",
                "id" => "profile_recovery_id_required",
                "profileId" => "profile_recovery_profile_id_required",
                "sessionName" => "profile_recovery_session_name_required",
                "recoveryId" => "profile_recovery_recovery_id_required",
                "scope" => "profile_recovery_scope_required",
                "planFile" => "profile_recovery_plan_file_required",
                "profileCapabilityFile" => "profile_recovery_profile_capability_file_required",
                _ => "profile_recovery_argument_required",
            }
            .to_string()
        })
}

fn optional_command_string(command: &Value, field: &str) -> Option<String> {
    command
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn optional_command_string_array(command: &Value, field: &str) -> Result<Vec<String>, String> {
    let Some(values) = command.get(field) else {
        return Ok(Vec::new());
    };
    let values = values.as_array().ok_or_else(|| {
        match field {
            "targetServiceIds" => "profile_recovery_target_service_ids_invalid",
            _ => "profile_recovery_argument_invalid",
        }
        .to_string()
    })?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    match field {
                        "targetServiceIds" => "profile_recovery_target_service_ids_invalid",
                        _ => "profile_recovery_argument_invalid",
                    }
                    .to_string()
                })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn plan_principal_reconciliation(
    state: &ServiceState,
    intent: ProfileAcquisitionIntent,
    profile_identity_digest: String,
    owner: &crate::runtime_owner_transfer::ProfileOwner,
    binding_present: bool,
    created_at: &str,
    expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
) -> Result<ProfileAcquisitionOutcome, String> {
    if seal_key.len() < 32 || idempotency_key.trim().is_empty() {
        return Err("profile_recovery_plan_invalid".to_string());
    }
    let blocker_code = if binding_present {
        "existing_session_profile_identity_inconsistent"
    } else {
        "existing_session_profile_identity_unproven"
    };
    let identities = RecoveryIdentityJoins {
        principal_id: intent.principal_id.clone(),
        profile_id: intent.profile_id.clone(),
        profile_identity_digest,
        lifecycle_owner_id: owner.owner_id.clone(),
        lifecycle_owner_generation: owner.owner_generation,
        durable_browser_id: owner.browser_id.clone(),
        daemon_session_route: owner.daemon_session_route.clone(),
        service_session_id: state.sessions.values().find_map(|session| {
            session
                .browser_ids
                .iter()
                .any(|browser_id| browser_id == &owner.browser_id)
                .then(|| session.id.clone())
        }),
        process_instance_digest: owner.process_instance_digest.clone(),
        presentation_route_id: None,
    };
    let blocker = DominantBlocker {
        code: blocker_code.to_string(),
        recoverable: true,
        detail: "The process-backed browser exists, but its exact authenticated principal and profile binding requires reviewed reconciliation."
            .to_string(),
    };
    let evidence = vec![
        RecoveryEvidence {
            code: "current_process_proven".to_string(),
            subject_id: owner.browser_id.clone(),
        },
        RecoveryEvidence {
            code: blocker_code.to_string(),
            subject_id: owner.browser_id.clone(),
        },
    ];
    let action = MitigationAction {
        schema_version: PROFILE_MITIGATION_ACTION_SCHEMA_V1.to_string(),
        action_id: digest_json(&(
            "reconcile_exact_principal_profile_identity",
            state.runtime_owner_registry.revision(),
            &identities,
        ))?,
        action_type: MitigationActionType::ReconcileExactPrincipalProfileIdentity,
        effect_authority: RecoveryEffectAuthority::ExactProfileGraph,
        preconditions: vec![
            "profile_capability_current".to_string(),
            "profile_identity_digest_matches".to_string(),
            "owner_generation_matches".to_string(),
            "current_process_identity_matches".to_string(),
            "foreign_principal_absent".to_string(),
        ],
        expected_postconditions: vec![
            "principal_profile_binding_current".to_string(),
            "existing_browser_preserved".to_string(),
            "duplicate_launch_absent".to_string(),
        ],
        compensation: vec!["retain_existing_binding_on_compare_and_swap_failure".to_string()],
    };
    let idempotency_key_digest = digest_text(idempotency_key);
    let recovery_id = digest_json(&(
        "profile-recovery",
        &identities.profile_identity_digest,
        identities.lifecycle_owner_generation,
        &idempotency_key_digest,
    ))?;
    let producer_build_identity = crate::native::service_failure_journal::current_build_identity();
    let plan_id = digest_json(&(
        PROFILE_RECOVERY_PLAN_SCHEMA_V1,
        &recovery_id,
        state.state_revision(),
        state.runtime_owner_registry.revision(),
        &identities,
        &blocker,
        &action,
        &intent,
        &producer_build_identity,
        created_at,
        expires_at,
    ))?;
    let mut plan = RecoveryPlan {
        schema_version: PROFILE_RECOVERY_PLAN_SCHEMA_V1.to_string(),
        plan_id,
        recovery_id,
        created_at: created_at.to_string(),
        expires_at: expires_at.to_string(),
        idempotency_key_digest,
        service_state_revision: state.state_revision(),
        runtime_owner_revision: state.runtime_owner_registry.revision(),
        producer_build_identity,
        identities,
        dominant_blocker: blocker.clone(),
        evidence: evidence.clone(),
        actions: vec![action],
        original_intent: intent,
        integrity_seal: String::new(),
    };
    plan.integrity_seal = seal_recovery_plan(&plan, seal_key)?;
    Ok(ProfileAcquisitionOutcome {
        schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
        state: ProfileAcquisitionState::RecoveryAvailable,
        dominant_blocker: Some(blocker),
        automatic: false,
        browser_id: None,
        daemon_session_route: None,
        recovery: Some(plan),
        next_action: Some("review_recovery_plan".to_string()),
        evidence,
    })
}

pub(crate) fn plan_terminal_owner_recovery(
    state: &ServiceState,
    intent: ProfileAcquisitionIntent,
    created_at: &str,
    expires_at: &str,
    idempotency_key: &str,
    seal_key: &[u8],
) -> Result<ProfileAcquisitionOutcome, String> {
    if seal_key.len() < 32 || idempotency_key.trim().is_empty() {
        return Err("profile_recovery_plan_invalid".to_string());
    }
    let profile = state
        .profiles
        .get(&intent.profile_id)
        .ok_or_else(|| "profile_recovery_profile_missing".to_string())?;
    let profile_identity_digest = recovery_profile_identity_digest(profile)?;
    let owner = state
        .runtime_owner_registry
        .owner(&profile_identity_digest)
        .ok_or_else(|| "profile_recovery_owner_missing".to_string())?;
    let lifecycle = state
        .runtime_owner_registry
        .lifecycle_records()
        .get(&owner.browser_id)
        .ok_or_else(|| "profile_recovery_lifecycle_missing".to_string())?;
    let active_profile_lease_session_ids =
        active_conflicting_profile_lease_session_ids(state, &intent.profile_id, &owner.browser_id);
    let current_process_proven = state
        .browsers
        .get(&owner.browser_id)
        .is_some_and(|browser| browser.pid.is_some());
    let ready_inert_lock_evidence = preserving_profile_lock_evidence(profile);
    let exact_terminal = lifecycle.profile_identity_digest == profile_identity_digest
        && lifecycle.logical_browser_id == owner.browser_id
        && lifecycle.owner_generation == owner.owner_generation
        && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Terminal
        && lifecycle.cleanup_obligation_state == CleanupObligationState::Satisfied
        && terminal_process_absence_evidence(lifecycle)
        && terminal_profile_lock_release_evidence(lifecycle)
        && active_profile_lease_session_ids.is_empty()
        && !current_process_proven
        && owner.pending_transfer.is_none();
    let exact_ready_inert = lifecycle.profile_identity_digest == profile_identity_digest
        && lifecycle.logical_browser_id == owner.browser_id
        && lifecycle.owner_generation == owner.owner_generation
        && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Ready
        && lifecycle.cleanup_obligation_state == CleanupObligationState::Owned
        && terminal_process_absence_evidence(lifecycle)
        && ready_inert_lock_evidence.is_some()
        && active_profile_lease_session_ids.is_empty()
        && state.browsers.get(&owner.browser_id).is_none_or(|browser| {
            browser.pid.is_none()
                && browser
                    .profile_id
                    .as_deref()
                    .is_none_or(|profile_id| profile_id == intent.profile_id)
        })
        && !state
            .browser_process_identities
            .contains_key(&owner.browser_id)
        && owner.pending_transfer.is_none();
    if !exact_terminal && !exact_ready_inert {
        return Ok(blocked_outcome(owner.browser_id.clone(), lifecycle));
    }

    let identities = RecoveryIdentityJoins {
        principal_id: intent.principal_id.clone(),
        profile_id: intent.profile_id.clone(),
        profile_identity_digest,
        lifecycle_owner_id: owner.owner_id.clone(),
        lifecycle_owner_generation: owner.owner_generation,
        durable_browser_id: owner.browser_id.clone(),
        daemon_session_route: owner.daemon_session_route.clone(),
        service_session_id: state.sessions.values().find_map(|session| {
            session
                .browser_ids
                .iter()
                .any(|browser_id| browser_id == &owner.browser_id)
                .then(|| session.id.clone())
        }),
        process_instance_digest: owner.process_instance_digest.clone(),
        presentation_route_id: None,
    };
    let blocker = DominantBlocker {
        code: if exact_ready_inert {
            "runtime_browser_record_missing"
        } else {
            "terminal_owner_cleanup_satisfied"
        }
        .to_string(),
        recoverable: true,
        detail: if exact_ready_inert {
            "The exact retained owner has no browser or process record, process absence is proven, and the profile lock posture permits preserving repair."
        } else {
            "The exact retained owner is terminal, cleanup is satisfied, and process absence is proven."
        }
        .to_string(),
    };
    let mut evidence = lifecycle
        .terminal_evidence
        .iter()
        .map(|code| RecoveryEvidence {
            code: code.clone(),
            subject_id: owner.browser_id.clone(),
        })
        .collect::<Vec<_>>();
    if let Some(code) = ready_inert_lock_evidence {
        if !evidence.iter().any(|item| item.code == code) {
            evidence.push(RecoveryEvidence {
                code,
                subject_id: owner.browser_id.clone(),
            });
        }
    }
    let action_type = if exact_ready_inert {
        MitigationActionType::SupersedeInertOwner
    } else {
        MitigationActionType::SupersedeTerminalOwner
    };
    let action_name = if exact_ready_inert {
        "supersede_ready_inert_owner"
    } else {
        "supersede_terminal_owner"
    };
    let action = MitigationAction {
        schema_version: PROFILE_MITIGATION_ACTION_SCHEMA_V1.to_string(),
        action_id: digest_json(&(
            action_name,
            state.runtime_owner_registry.revision(),
            &identities,
        ))?,
        action_type,
        effect_authority: RecoveryEffectAuthority::ExactProfileGraph,
        preconditions: vec![
            "exact_profile_graph_matches".to_string(),
            "profile_identity_digest_matches".to_string(),
            "owner_generation_matches".to_string(),
            if exact_ready_inert {
                "ready_owner_runtime_inert"
            } else {
                "terminal_cleanup_satisfied"
            }
            .to_string(),
            "exact_process_absence_proven".to_string(),
            "profile_lock_cleanup_safe".to_string(),
            "foreign_lease_absent".to_string(),
        ],
        expected_postconditions: vec![
            "replacement_generation_is_unique".to_string(),
            "durable_browser_history_preserved".to_string(),
            "original_acquisition_retried".to_string(),
        ],
        compensation: vec!["retain_exact_cleanup_obligation_on_uncertain_effect".to_string()],
    };
    let idempotency_key_digest = digest_text(idempotency_key);
    let recovery_id = digest_json(&(
        "profile-recovery",
        &identities.profile_identity_digest,
        identities.lifecycle_owner_generation,
        &idempotency_key_digest,
    ))?;
    let producer_build_identity = crate::native::service_failure_journal::current_build_identity();
    let plan_id = digest_json(&(
        PROFILE_RECOVERY_PLAN_SCHEMA_V1,
        &recovery_id,
        state.state_revision(),
        state.runtime_owner_registry.revision(),
        &identities,
        &blocker,
        &action,
        &intent,
        &producer_build_identity,
        created_at,
        expires_at,
    ))?;
    let mut plan = RecoveryPlan {
        schema_version: PROFILE_RECOVERY_PLAN_SCHEMA_V1.to_string(),
        plan_id,
        recovery_id,
        created_at: created_at.to_string(),
        expires_at: expires_at.to_string(),
        idempotency_key_digest,
        service_state_revision: state.state_revision(),
        runtime_owner_revision: state.runtime_owner_registry.revision(),
        producer_build_identity,
        identities,
        dominant_blocker: blocker.clone(),
        evidence: evidence.clone(),
        actions: vec![action],
        original_intent: intent,
        integrity_seal: String::new(),
    };
    plan.integrity_seal = seal_recovery_plan(&plan, seal_key)?;
    Ok(ProfileAcquisitionOutcome {
        schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
        state: ProfileAcquisitionState::RecoveryAvailable,
        dominant_blocker: Some(blocker),
        automatic: false,
        browser_id: None,
        daemon_session_route: None,
        recovery: Some(plan),
        next_action: Some("apply_recovery".to_string()),
        evidence,
    })
}

pub(crate) async fn apply_terminal_owner_recovery<R, F, Fut>(
    repository: &R,
    plan: &RecoveryPlan,
    now: &str,
    seal_key: &[u8],
    retry_acquisition: F,
) -> Result<RecoveryApplyOutcome, String>
where
    R: ServiceStateRepository,
    F: FnOnce(ProfileAcquisitionIntent) -> Fut,
    Fut: Future<Output = Result<ProfileAcquisitionRetryResult, String>>,
{
    verify_plan_integrity(plan, seal_key)?;
    let snapshot = repository.load_snapshot()?;
    if let Some(receipt) = snapshot
        .replay_profile_recovery(profile_recovery_receipt_identity(plan))
        .map_err(profile_recovery_receipt_replay_error)?
    {
        return Ok(replay_outcome(receipt));
    }
    validate_plan_preconditions(&snapshot, plan, now)?;

    let acquired = retry_acquisition(plan.original_intent.clone()).await?;
    repository.mutate(|state| {
        if let Some(receipt) = state
            .replay_profile_recovery(profile_recovery_receipt_identity(plan))
            .map_err(profile_recovery_receipt_replay_error)?
        {
            return Ok(replay_outcome(receipt));
        }
        let owner = state
            .runtime_owner_registry
            .owner(&plan.identities.profile_identity_digest)
            .ok_or_else(|| "profile_recovery_postcondition_owner_missing".to_string())?;
        let expected_generation = plan
            .identities
            .lifecycle_owner_generation
            .checked_add(1)
            .ok_or_else(|| "profile_recovery_owner_generation_exhausted".to_string())?;
        let lifecycle = state
            .runtime_owner_registry
            .lifecycle_records()
            .get(&owner.browser_id)
            .ok_or_else(|| "profile_recovery_postcondition_lifecycle_missing".to_string())?;
        let principal_binding = state
            .runtime_owner_registry
            .principal_bindings()
            .get(&plan.identities.profile_identity_digest);
        if owner.owner_generation != expected_generation
            || owner.browser_id != acquired.browser_id
            || owner.daemon_session_route != acquired.daemon_session_route
            || lifecycle.profile_identity_digest != plan.identities.profile_identity_digest
            || lifecycle.owner_generation != expected_generation
            || lifecycle.lifecycle_state != RuntimeLaneLifecycleState::Ready
            || lifecycle.cleanup_obligation_state != CleanupObligationState::Owned
            || principal_binding.is_none_or(|binding| {
                binding.principal_id != plan.identities.principal_id
                    || binding.profile_id != plan.identities.profile_id
                    || binding.owner_generation != expected_generation
                    || binding.provenance != ServicePrincipalProvenance::RegisteredCapability
            })
        {
            return Err("profile_recovery_postcondition_mismatch".to_string());
        }
        if plan.identities.durable_browser_id != acquired.browser_id {
            repair_stale_runtime_references(
                state,
                &plan.identities.durable_browser_id,
                &acquired.browser_id,
            );
        }
        let receipt = RecoveryReceipt {
            schema_version: PROFILE_RECOVERY_RECEIPT_SCHEMA_V1.to_string(),
            recovery_id: plan.recovery_id.clone(),
            plan_id: plan.plan_id.clone(),
            principal_id: plan.identities.principal_id.clone(),
            profile_id: plan.identities.profile_id.clone(),
            producer_build_identity: Some(plan.producer_build_identity.clone()),
            terminal_result: "applied".to_string(),
            precondition_comparison: "matched".to_string(),
            attempted_operation_ids: plan
                .actions
                .iter()
                .map(|action| action.action_id.clone())
                .collect(),
            compensation_result: "not_required".to_string(),
            final_state_revision: state.runtime_owner_registry.revision(),
            acquisition_retry_state: ProfileAcquisitionState::Acquired,
            browser_id: acquired.browser_id.clone(),
            daemon_session_route: acquired.daemon_session_route.clone(),
        };
        state.record_profile_recovery(receipt.clone());
        Ok(RecoveryApplyOutcome {
            acquisition: acquired_outcome(&receipt),
            receipt,
            replayed: false,
        })
    })
}

fn repair_stale_runtime_references(
    state: &mut ServiceState,
    stale_browser_id: &str,
    replacement_browser_id: &str,
) {
    let stale_session_ids = state
        .sessions
        .values()
        .filter(|session| session.browser_ids.iter().any(|id| id == stale_browser_id))
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let stale_tab_ids = state
        .tabs
        .values()
        .filter(|tab| tab.browser_id == stale_browser_id)
        .map(|tab| tab.id.clone())
        .collect::<Vec<_>>();
    state
        .tabs
        .retain(|_, tab| tab.browser_id != stale_browser_id);
    for session in state.sessions.values_mut() {
        session.browser_ids.retain(|id| id != stale_browser_id);
        session.tab_ids.retain(|id| !stale_tab_ids.contains(id));
    }
    state
        .sessions
        .retain(|id, session| !stale_session_ids.contains(id) || !session.browser_ids.is_empty());
    state.browsers.remove(stale_browser_id);
    state.browser_process_identities.remove(stale_browser_id);
    for allocation in state
        .display_allocations
        .values_mut()
        .filter(|allocation| allocation.owner_browser_id.as_deref() == Some(stale_browser_id))
    {
        allocation.owner_browser_id = None;
        allocation.owner_session_id = None;
        allocation.profile_id = None;
        allocation.browser_build = None;
        allocation.pid_hints = None;
        allocation.state = "warm_idle".to_string();
    }
    for route in state
        .remote_view_routes
        .values_mut()
        .filter(|route| route.browser_id.as_deref() == Some(stale_browser_id))
    {
        route.browser_id = None;
        route.session_id = None;
        route.state = "available".to_string();
    }
    for session in state.sessions.values_mut().filter(|session| {
        session
            .browser_ids
            .iter()
            .any(|id| id == replacement_browser_id)
    }) {
        session.browser_ids.sort();
        session.browser_ids.dedup();
    }
}

fn validate_plan_preconditions(
    state: &ServiceState,
    plan: &RecoveryPlan,
    now: &str,
) -> Result<(), String> {
    let now = chrono::DateTime::parse_from_rfc3339(now)
        .map_err(|_| "profile_recovery_now_invalid".to_string())?;
    let expires_at = chrono::DateTime::parse_from_rfc3339(&plan.expires_at)
        .map_err(|_| "profile_recovery_expiry_invalid".to_string())?;
    if now >= expires_at {
        return Err("profile_recovery_plan_expired".to_string());
    }
    // Service request/job bookkeeping advances the global envelope revision
    // between a plan response and its subsequent apply request. The recovery
    // authority is the exact profile graph below plus the independently
    // revisioned runtime-owner registry, not unrelated control-plane history.
    if state.runtime_owner_registry.revision() != plan.runtime_owner_revision {
        return Err("profile_recovery_plan_stale".to_string());
    }
    let profile = state
        .profiles
        .get(&plan.identities.profile_id)
        .ok_or_else(|| "profile_recovery_plan_stale".to_string())?;
    let profile_digest = recovery_profile_identity_digest(profile)
        .map_err(|_| "profile_recovery_plan_stale".to_string())?;
    let owner = state
        .runtime_owner_registry
        .owner(&plan.identities.profile_identity_digest)
        .ok_or_else(|| "profile_recovery_plan_stale".to_string())?;
    let lifecycle = state
        .runtime_owner_registry
        .lifecycle_records()
        .get(&plan.identities.durable_browser_id)
        .ok_or_else(|| "profile_recovery_plan_stale".to_string())?;
    let active_profile_lease_session_ids = active_conflicting_profile_lease_session_ids(
        state,
        &plan.identities.profile_id,
        &plan.identities.durable_browser_id,
    );
    let current_process_proven = state
        .browsers
        .get(&plan.identities.durable_browser_id)
        .is_some_and(|browser| browser.pid.is_some());
    let identity_exact = profile_digest == plan.identities.profile_identity_digest
        && plan.original_intent.principal_id == plan.identities.principal_id
        && plan.original_intent.profile_id == plan.identities.profile_id
        && owner.owner_id == plan.identities.lifecycle_owner_id
        && owner.owner_generation == plan.identities.lifecycle_owner_generation
        && owner.browser_id == plan.identities.durable_browser_id
        && owner.daemon_session_route == plan.identities.daemon_session_route
        && owner.process_instance_digest == plan.identities.process_instance_digest
        && owner.pending_transfer.is_none()
        && lifecycle.profile_identity_digest == plan.identities.profile_identity_digest
        && lifecycle.owner_generation == plan.identities.lifecycle_owner_generation
        && terminal_process_absence_evidence(lifecycle)
        && active_profile_lease_session_ids.is_empty()
        && !current_process_proven;
    let exact_terminal = lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Terminal
        && lifecycle.cleanup_obligation_state == CleanupObligationState::Satisfied
        && terminal_profile_lock_release_evidence(lifecycle);
    let exact_ready_inert = plan
        .actions
        .first()
        .is_some_and(|action| action.action_type == MitigationActionType::SupersedeInertOwner)
        && lifecycle.lifecycle_state == RuntimeLaneLifecycleState::Ready
        && lifecycle.cleanup_obligation_state == CleanupObligationState::Owned
        && state
            .browsers
            .get(&plan.identities.durable_browser_id)
            .is_none_or(|browser| {
                browser.pid.is_none()
                    && browser
                        .profile_id
                        .as_deref()
                        .is_none_or(|profile_id| profile_id == plan.identities.profile_id)
            })
        && !state
            .browser_process_identities
            .contains_key(&plan.identities.durable_browser_id)
        && preserving_profile_lock_evidence(profile).is_some();
    let exact = identity_exact && (exact_terminal || exact_ready_inert);
    if !exact {
        return Err("profile_recovery_plan_stale".to_string());
    }
    Ok(())
}

fn active_conflicting_profile_lease_session_ids(
    state: &ServiceState,
    profile_id: &str,
    stale_browser_id: &str,
) -> Vec<String> {
    state
        .sessions
        .values()
        .filter(|session| {
            session.profile_id.as_deref() == Some(profile_id)
                && matches!(
                    session.lease,
                    super::service_model::LeaseState::Shared
                        | super::service_model::LeaseState::Exclusive
                        | super::service_model::LeaseState::HumanTakeover
                )
                && !(session.browser_ids.len() == 1 && session.browser_ids[0] == stale_browser_id)
        })
        .map(|session| session.id.clone())
        .collect()
}

fn terminal_process_absence_evidence(
    lifecycle: &crate::runtime_owner_transfer::RuntimeLifecycleRecord,
) -> bool {
    lifecycle.terminal_evidence.iter().any(|evidence| {
        evidence == "exact_process_exited"
            || evidence.starts_with("service_reconcile_process_group_absent:")
    })
}

fn terminal_profile_lock_release_evidence(
    lifecycle: &crate::runtime_owner_transfer::RuntimeLifecycleRecord,
) -> bool {
    lifecycle.terminal_evidence.iter().any(|evidence| {
        evidence == "profile_lock_released"
            || evidence == "service_reconcile_profile_lock_absent"
            || evidence.starts_with("service_reconcile_profile_lock_stale_pid_absent:")
    })
}

fn preserving_profile_lock_evidence(
    profile: &super::service_model::BrowserProfile,
) -> Option<String> {
    let profile_root = std::path::Path::new(profile.user_data_dir.as_deref()?);
    let lock_path = profile_root.join("SingletonLock");
    match std::fs::symlink_metadata(&lock_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let all_absent = ["SingletonSocket", "SingletonCookie"].iter().all(|name| {
                match std::fs::symlink_metadata(profile_root.join(name)) {
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                    Ok(_) => false,
                }
            });
            all_absent.then(|| "profile_repair_profile_locks_absent".to_string())
        }
        Ok(_) => {
            #[cfg(unix)]
            {
                let pid = std::fs::read_link(&lock_path).ok().and_then(|target| {
                    target
                        .file_name()
                        .and_then(|name| name.to_str())
                        .and_then(|name| name.rsplit_once('-').map(|(_, pid)| pid))
                        .and_then(|pid| pid.parse::<u32>().ok())
                })?;
                crate::runtime_profile::profile_lock_process_assessment(profile_root, pid)
                    .authorizes_cleanup()
                    .then(|| format!("profile_repair_stale_lock_process_absent:{pid}"))
            }
            #[cfg(not(unix))]
            {
                None
            }
        }
        Err(_) => None,
    }
}

fn verify_plan_integrity(plan: &RecoveryPlan, seal_key: &[u8]) -> Result<(), String> {
    let action = plan
        .actions
        .first()
        .filter(|_| plan.actions.len() == 1)
        .ok_or_else(|| "profile_recovery_plan_invalid".to_string())?;
    let expected_plan_id = digest_json(&(
        PROFILE_RECOVERY_PLAN_SCHEMA_V1,
        &plan.recovery_id,
        plan.service_state_revision,
        plan.runtime_owner_revision,
        &plan.identities,
        &plan.dominant_blocker,
        action,
        &plan.original_intent,
        &plan.producer_build_identity,
        plan.created_at.as_str(),
        plan.expires_at.as_str(),
    ))?;
    let expected_seal = seal_recovery_plan(plan, seal_key)?;
    if plan.schema_version != PROFILE_RECOVERY_PLAN_SCHEMA_V1
        || plan.plan_id != expected_plan_id
        || plan.integrity_seal != expected_seal
    {
        return Err("profile_recovery_plan_integrity_mismatch".to_string());
    }
    Ok(())
}

fn seal_recovery_plan(plan: &RecoveryPlan, seal_key: &[u8]) -> Result<String, String> {
    if seal_key.len() < 32 {
        return Err("profile_recovery_plan_invalid".to_string());
    }
    let mut projection = serde_json::to_value(plan)
        .map_err(|error| format!("profile_recovery_contract_encode_failed:{error}"))?;
    projection["integritySeal"] = serde_json::Value::String(String::new());
    let encoded = serde_json::to_vec(&projection)
        .map_err(|error| format!("profile_recovery_contract_encode_failed:{error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"agent-browser.profile-recovery-seal.v1\0");
    hasher.update(seal_key);
    hasher.update(b"\0");
    hasher.update(encoded);
    hasher.update(b"\0");
    hasher.update(seal_key);
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

fn profile_recovery_receipt_identity(plan: &RecoveryPlan) -> ProfileRecoveryReceiptIdentity<'_> {
    ProfileRecoveryReceiptIdentity {
        recovery_id: &plan.recovery_id,
        plan_id: &plan.plan_id,
        principal_id: &plan.identities.principal_id,
        profile_id: &plan.identities.profile_id,
        producer_build_identity: &plan.producer_build_identity,
    }
}

fn profile_recovery_receipt_replay_error(error: ProfileReceiptReplayError) -> String {
    match error {
        ProfileReceiptReplayError::RecoveryReceiptConflict => {
            "profile_recovery_receipt_conflict".to_string()
        }
        ProfileReceiptReplayError::LeaseAuthorityMismatch
        | ProfileReceiptReplayError::ResetReceiptConflict => {
            unreachable!("recovery replay returned an unrelated receipt error")
        }
    }
}

fn profile_reset_receipt_replay_error(error: ProfileReceiptReplayError) -> String {
    match error {
        ProfileReceiptReplayError::ResetReceiptConflict => {
            "profile_reset_receipt_conflict".to_string()
        }
        ProfileReceiptReplayError::LeaseAuthorityMismatch
        | ProfileReceiptReplayError::RecoveryReceiptConflict => {
            unreachable!("reset replay returned an unrelated receipt error")
        }
    }
}

fn replay_outcome(receipt: RecoveryReceipt) -> RecoveryApplyOutcome {
    RecoveryApplyOutcome {
        acquisition: acquired_outcome(&receipt),
        receipt,
        replayed: true,
    }
}

fn acquired_outcome(receipt: &RecoveryReceipt) -> ProfileAcquisitionOutcome {
    ProfileAcquisitionOutcome {
        schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
        state: ProfileAcquisitionState::Acquired,
        dominant_blocker: None,
        automatic: true,
        browser_id: Some(receipt.browser_id.clone()),
        daemon_session_route: Some(receipt.daemon_session_route.clone()),
        recovery: None,
        next_action: None,
        evidence: vec![RecoveryEvidence {
            code: "recovery_receipt_persisted".to_string(),
            subject_id: receipt.recovery_id.clone(),
        }],
    }
}

fn blocked_outcome(
    browser_id: String,
    lifecycle: &crate::runtime_owner_transfer::RuntimeLifecycleRecord,
) -> ProfileAcquisitionOutcome {
    ProfileAcquisitionOutcome {
        schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
        state: ProfileAcquisitionState::Blocked,
        dominant_blocker: Some(DominantBlocker {
            code: "terminal_owner_evidence_incomplete".to_string(),
            recoverable: false,
            detail: "The retained lifecycle owner lacks exact terminal cleanup and process-absence proof."
                .to_string(),
        }),
        automatic: false,
        browser_id: None,
        daemon_session_route: None,
        recovery: None,
        next_action: Some("inspect_lifecycle_owner".to_string()),
        evidence: lifecycle
            .terminal_evidence
            .iter()
            .map(|code| RecoveryEvidence {
                code: code.clone(),
                subject_id: browser_id.clone(),
            })
            .collect(),
    }
}

fn blocked_outcome_with_recourse(
    code: &str,
    recoverable: bool,
    detail: &str,
    next_action: &str,
    evidence: Vec<RecoveryEvidence>,
) -> ProfileAcquisitionOutcome {
    ProfileAcquisitionOutcome {
        schema_version: PROFILE_ACQUISITION_OUTCOME_SCHEMA_V1.to_string(),
        state: ProfileAcquisitionState::Blocked,
        dominant_blocker: Some(DominantBlocker {
            code: code.to_string(),
            recoverable,
            detail: detail.to_string(),
        }),
        automatic: false,
        browser_id: None,
        daemon_session_route: None,
        recovery: None,
        next_action: Some(next_action.to_string()),
        evidence,
    }
}

fn digest_text(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn digest_json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_vec(value)
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
        .map_err(|error| format!("profile_recovery_contract_encode_failed:{error}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn recovery_field_refusals_have_public_snake_case_codes() {
        assert_eq!(
            super::required_command_string(&serde_json::json!({}), "profileId")
                .err()
                .unwrap(),
            "profile_recovery_profile_id_required"
        );
        assert_eq!(
            super::required_command_string(&serde_json::json!({}), "profileCapabilityFile")
                .err()
                .unwrap(),
            "profile_recovery_profile_capability_file_required"
        );
        assert_eq!(
            super::absolute_command_path(&serde_json::json!({"planFile":"relative"}), "planFile")
                .err()
                .unwrap(),
            "profile_recovery_plan_file_must_be_absolute"
        );
        assert_eq!(
            super::optional_command_string_array(
                &serde_json::json!({"targetServiceIds":[1]}),
                "targetServiceIds"
            )
            .err()
            .unwrap(),
            "profile_recovery_target_service_ids_invalid"
        );
        assert_eq!(
            super::required_command_string(&serde_json::json!({}), "futureField")
                .err()
                .unwrap(),
            "profile_recovery_argument_required"
        );
    }
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::native::runtime_lifecycle::{ManagedLaneRegistration, RuntimeLifecycleAuthority};
    use crate::native::service_model::{
        BrowserProcess, BrowserProfile, BrowserSession, BrowserTab, LeaseState,
        ProfileTargetReadiness,
    };
    use crate::native::service_store::ServiceStateRepository;
    use crate::runtime_owner_transfer::{
        ProfileOwner, ProfileOwnerState, RuntimeLifecycleRecord, RuntimeOwnerRegistry,
    };

    #[cfg(target_os = "linux")]
    #[test]
    fn protected_owner_disposition_never_turns_uncertain_custody_into_adoption() {
        use ProtectedAuthorityObservationState::{Absent, Current, Stale, Uncertain};

        assert_eq!(
            protected_existing_owner_disposition(Stale, Current, Absent, false),
            ProtectedExistingOwnerDisposition::Adopt
        );
        assert_eq!(
            protected_existing_owner_disposition(Stale, Current, Uncertain, false),
            ProtectedExistingOwnerDisposition::EffectChannelCustodyUnproven
        );
        assert_eq!(
            protected_existing_owner_disposition(Current, Stale, Current, false),
            ProtectedExistingOwnerDisposition::ReconcileThenColdLaunch
        );
        assert_eq!(
            protected_existing_owner_disposition(Current, Current, Current, true),
            ProtectedExistingOwnerDisposition::ReconstructCurrentHolder
        );
        assert_eq!(
            protected_existing_owner_disposition(Current, Current, Current, false),
            ProtectedExistingOwnerDisposition::ExactCurrentConflict
        );
        assert_eq!(
            protected_existing_owner_disposition(Stale, Uncertain, Uncertain, false),
            ProtectedExistingOwnerDisposition::PhysicalOccupancyUncertain
        );
    }

    fn state() -> ServiceState {
        state_for_profile_path("/tmp/agent-browser-p137/recovery-contract")
    }

    fn state_for_profile_path(profile_path: &str) -> ServiceState {
        let profile_identity_digest =
            agent_browser_lease_authority::canonical_profile_identity_digest(std::path::Path::new(
                profile_path,
            ))
            .unwrap();
        let browser_id = "session:durable-browser".to_string();
        ServiceState {
            profiles: BTreeMap::from([(
                "last30days-facebook".to_string(),
                BrowserProfile {
                    id: "last30days-facebook".to_string(),
                    name: "Last30days Facebook".to_string(),
                    user_data_dir: Some(profile_path.to_string()),
                    ..BrowserProfile::default()
                },
            )]),
            runtime_owner_registry: crate::runtime_owner_transfer::RuntimeOwnerRegistryFixture {
                registry_revision: 55,
                owner_records: BTreeMap::from([(
                    profile_identity_digest.clone(),
                    ProfileOwner {
                        owner_id: "owner:generation-55".to_string(),
                        profile_identity_digest: profile_identity_digest.clone(),
                        state: ProfileOwnerState::Ready,
                        owner_generation: 55,
                        browser_id: browser_id.clone(),
                        daemon_session_route: "handoff-a79ef2887412addf".to_string(),
                        process_instance_digest: digest_text("old-process"),
                        browser_family: "chrome".to_string(),
                        cdp_endpoint_identity_digest: digest_text("old-cdp"),
                        target_set_digest: digest_text("old-targets"),
                        pending_transfer: None,
                        last_transition: None,
                    },
                )]),
                lifecycle_rows: BTreeMap::from([(
                    browser_id.clone(),
                    RuntimeLifecycleRecord {
                        logical_browser_id: browser_id,
                        profile_identity_digest,
                        owner_generation: 55,
                        lifecycle_state: RuntimeLaneLifecycleState::Terminal,
                        cleanup_obligation_state: CleanupObligationState::Satisfied,
                        terminal_evidence: vec![
                            "exact_process_exited".to_string(),
                            "profile_lock_released".to_string(),
                        ],
                        ..RuntimeLifecycleRecord::default()
                    },
                )]),
                ..crate::runtime_owner_transfer::RuntimeOwnerRegistryFixture::default()
            }
            .into_registry(),
            ..ServiceState::default()
        }
    }

    #[test]
    fn retry_route_reuses_exact_owner_and_falls_back_only_without_owner() {
        let owned = state();
        let authority = AuthenticatedServicePrincipal {
            principal_id: "principal:last30days".to_string(),
            profile_id: "last30days-facebook".to_string(),
            capability_id: "capability:test".to_string(),
            capability_revision: 1,
            provenance: ServicePrincipalProvenance::RegisteredCapability,
        };
        assert_eq!(
            profile_acquisition_retry_route(&owned, &authority).unwrap(),
            "handoff-a79ef2887412addf"
        );

        let mut unowned = owned;
        unowned.runtime_owner_registry = RuntimeOwnerRegistry::default();
        let cold_route = profile_acquisition_retry_route(&unowned, &authority).unwrap();
        assert_ne!(cold_route, "default");
        assert!(cold_route.starts_with("principal-profile-"));
        assert!(crate::validation::is_valid_session_name(&cold_route));
    }

    fn intent() -> ProfileAcquisitionIntent {
        ProfileAcquisitionIntent {
            principal_id: "principal:last30days".to_string(),
            profile_id: "last30days-facebook".to_string(),
            service_name: "Last30days".to_string(),
            agent_name: "last30days-agent".to_string(),
            task_name: "acquire-facebook-profile".to_string(),
            target_service_ids: vec!["facebook".to_string()],
        }
    }

    fn authority() -> AuthenticatedServicePrincipal {
        AuthenticatedServicePrincipal {
            principal_id: "principal:last30days".to_string(),
            profile_id: "last30days-facebook".to_string(),
            capability_id: "capability:test".to_string(),
            capability_revision: 1,
            provenance: ServicePrincipalProvenance::RegisteredCapability,
        }
    }

    #[test]
    fn acquired_profile_refreshes_same_capability_binding_to_new_owner_generation() {
        let mut initial = state();
        let profile_identity_digest = initial
            .runtime_owner_registry
            .owners()
            .keys()
            .next()
            .unwrap()
            .clone();
        crate::runtime_owner_transfer::edit_registry_fixture(&mut initial.runtime_owner_registry)
            .principal_records
            .insert(
                profile_identity_digest.clone(),
                crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                    principal_id: "principal:last30days".to_string(),
                    profile_id: "last30days-facebook".to_string(),
                    profile_identity_digest: profile_identity_digest.clone(),
                    capability_id: "capability:test".to_string(),
                    provenance: ServicePrincipalProvenance::RegisteredCapability,
                    owner_generation: 55,
                },
            );
        let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
            &mut initial.runtime_owner_registry,
        );
        let owner = registry_fixture
            .owner_records
            .get_mut(&profile_identity_digest)
            .unwrap();
        owner.owner_generation = 56;
        owner.daemon_session_route = "replacement-route".to_string();
        drop(registry_fixture);
        initial.sessions.insert(
            "replacement-route".to_string(),
            BrowserSession {
                id: "replacement-route".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                ..BrowserSession::default()
            },
        );
        let repository = MemoryRepository::new(initial);

        bind_acquired_profile_principal(&repository, &authority(), "replacement-route").unwrap();

        let current = repository.load_snapshot().unwrap();
        assert_eq!(
            current.runtime_owner_registry.principal_bindings()[&profile_identity_digest]
                .owner_generation,
            56
        );
        assert_eq!(
            current.sessions["replacement-route"]
                .principal_id
                .as_deref(),
            Some("principal:last30days")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protected_acquisition_launch_command_binds_exact_profile_without_a_bearer() {
        let command = protected_profile_acquisition_launch_command(
            &intent(),
            "principal-profile-protected",
            "/srv/agent-browser/profiles/last30days-facebook",
        );

        assert_eq!(command["action"], "tab_new");
        assert_eq!(command["profileId"], "last30days-facebook");
        assert_eq!(
            command["profile"],
            "/srv/agent-browser/profiles/last30days-facebook"
        );
        assert_eq!(command["sessionName"], "principal-profile-protected");
        assert!(command.get("leaseEffectAuthorization").is_none());
        assert!(command.get("leaseEffectOperationId").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn protected_acquisition_response_exposes_receipts_without_effect_authority() {
        use agent_browser_lease_authority::{
            ProtectedBrowserOwner, ProtectedEphemeralProfileClaim,
        };

        let claim = ProtectedEphemeralProfileClaim {
            resource: LeaseResourceKey::profile("last30days-facebook"),
            claim_id: "claim:protected".to_string(),
            principal_id: "principal:protected".to_string(),
            capability_id: "capability:protected".to_string(),
            capability_revision: 3,
            claim_revision: 5,
            fencing_token: 7,
            expires_at: "2026-09-01T18:00:00Z".to_string(),
        };
        let owner = ProtectedBrowserOwner {
            authority_receipt_id: "effect-receipt:protected".to_string(),
            owner_id: "owner:protected".to_string(),
            owner_generation: 11,
            logical_browser_id: "browser:principal-profile-protected".to_string(),
            daemon_session_route: "principal-profile-protected".to_string(),
            process_instance_digest: format!("sha256:{}", "2".repeat(64)),
            process_pid: 42111,
            revision: 13,
        };

        let response = protected_profile_acquisition_response(&claim, &owner, false);

        assert_eq!(response["outcome"]["state"], "acquired");
        assert_eq!(response["leaseAuthority"]["kind"], "protected");
        assert_eq!(
            response["leaseAuthority"]["claim"]["claimId"],
            "claim:protected"
        );
        assert_eq!(response["leaseAuthority"]["owner"]["ownerGeneration"], 11);
        assert!(response.get("leaseEffectAuthorization").is_none());
        assert!(response.get("leaseAcquisitionReceipt").is_none());
    }

    #[test]
    fn acquisition_retry_command_preserves_authenticated_principal_identity() {
        let command = profile_acquisition_retry_command(&intent(), "recovery-route");

        assert_eq!(command["action"], "tab_new");
        assert_eq!(command["sessionName"], "recovery-route");
        assert_eq!(command["profileId"], "last30days-facebook");
        assert_eq!(command["clientSubjectId"], "principal:last30days");
        assert_eq!(command["identityAssurance"], "registered-capability");
        assert_eq!(command["servicePrincipalId"], "principal:last30days");
        assert_eq!(
            command["servicePrincipalProvenance"],
            "registered_capability"
        );
    }

    #[test]
    fn acquisition_retry_command_uses_principal_as_empty_service_name_fallback() {
        let mut intent = intent();
        intent.service_name.clear();

        let command = profile_acquisition_retry_command(&intent, "recovery-route");

        assert_eq!(command["serviceName"], "principal:last30days");
        assert_eq!(command["servicePrincipalId"], "principal:last30days");
    }

    #[test]
    fn recovery_launch_command_carries_the_exact_profile_path() {
        let command = profile_acquisition_recovery_launch_command(
            &intent(),
            "recovery-route",
            "/var/lib/agent-browser/profiles/last30days-facebook",
        );

        assert_eq!(
            command["profile"],
            "/var/lib/agent-browser/profiles/last30days-facebook"
        );
        assert_eq!(command["profileId"], "last30days-facebook");
        assert_eq!(command["sessionName"], "recovery-route");
    }

    #[test]
    fn recovery_apply_retires_only_the_exact_sealed_terminal_owner_binding() {
        let initial = state();
        let plan = plan_terminal_owner_recovery(
            &initial,
            intent(),
            "2026-09-11T12:00:00Z",
            "2026-09-11T12:05:00Z",
            "request-terminal-binding",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        let owner = initial
            .runtime_owner_registry
            .owner(&plan.identities.profile_identity_digest)
            .unwrap();
        let mut binding = Some(
            crate::runtime_owner_transfer::RuntimeOwnerBinding::effect_capable(
                crate::runtime_owner_transfer::OwnerAuthorityClaim::from_owner(owner),
            ),
        );

        retire_exact_recovery_owner_binding(&mut binding, &plan.identities).unwrap();

        assert!(binding.is_none());
    }

    #[test]
    fn recovery_apply_preserves_and_rejects_a_different_owner_binding() {
        let initial = state();
        let plan = plan_terminal_owner_recovery(
            &initial,
            intent(),
            "2026-09-11T12:00:00Z",
            "2026-09-11T12:05:00Z",
            "request-mismatched-binding",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        let owner = initial
            .runtime_owner_registry
            .owner(&plan.identities.profile_identity_digest)
            .unwrap();
        let mut claim = crate::runtime_owner_transfer::OwnerAuthorityClaim::from_owner(owner);
        claim.owner_generation += 1;
        let expected = crate::runtime_owner_transfer::RuntimeOwnerBinding::effect_capable(claim);
        let mut binding = Some(expected.clone());

        assert_eq!(
            retire_exact_recovery_owner_binding(&mut binding, &plan.identities).unwrap_err(),
            "profile_recovery_daemon_owner_binding_mismatch"
        );
        assert_eq!(binding, Some(expected));
    }

    #[derive(Clone)]
    struct MemoryRepository(Arc<Mutex<ServiceState>>);

    impl MemoryRepository {
        fn new(state: ServiceState) -> Self {
            Self(Arc::new(Mutex::new(state)))
        }
    }

    impl ServiceStateRepository for MemoryRepository {
        fn load_snapshot(&self) -> Result<ServiceState, String> {
            Ok(self.0.lock().unwrap().clone())
        }

        fn mutate<T>(
            &self,
            mut mutator: impl FnMut(&mut ServiceState) -> Result<T, String>,
        ) -> Result<T, String> {
            let mut state = self.0.lock().unwrap();
            let mut candidate = state.clone();
            let result = mutator(&mut candidate)?;
            *state = candidate;
            Ok(result)
        }
    }

    fn seal_key() -> &'static [u8] {
        b"synthetic-profile-capability-seal-key-with-at-least-thirty-two-bytes"
    }

    fn ready_state(principal_id: &str, include_binding: bool) -> ServiceState {
        let mut state = state();
        let profile_identity_digest = state
            .runtime_owner_registry
            .owners()
            .keys()
            .next()
            .unwrap()
            .clone();
        let owner = state
            .runtime_owner_registry
            .owners()
            .get(&profile_identity_digest)
            .unwrap()
            .clone();
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let lifecycle = registry_fixture
            .lifecycle_rows
            .get_mut(&owner.browser_id)
            .unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence.clear();
        drop(registry_fixture);
        state.browsers.insert(
            owner.browser_id.clone(),
            BrowserProcess {
                id: owner.browser_id.clone(),
                pid: Some(7137),
                ..BrowserProcess::default()
            },
        );
        if include_binding {
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry).principal_records.insert(
                profile_identity_digest.clone(),
                crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                    principal_id: principal_id.to_string(),
                    profile_id: "last30days-facebook".to_string(),
                    profile_identity_digest,
                    capability_id: "capability:test".to_string(),
                    provenance:
                        crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
                    owner_generation: owner.owner_generation,
                },
            );
        }
        state
    }

    #[test]
    fn acquisition_coordinator_reuses_current_process_backed_principal_lane() {
        let state = ready_state("principal:last30days", true);
        let outcome = plan_profile_acquisition(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-ready",
            seal_key(),
        )
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::Acquired);
        assert_eq!(
            outcome.browser_id.as_deref(),
            Some("session:durable-browser")
        );
        assert_eq!(
            outcome.daemon_session_route.as_deref(),
            Some("handoff-a79ef2887412addf")
        );
        assert!(outcome.recovery.is_none());
    }

    #[test]
    fn acquisition_coordinator_hard_blocks_current_foreign_principal() {
        let state = ready_state("principal:foreign", true);
        let outcome = plan_profile_acquisition(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-foreign",
            seal_key(),
        )
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::Blocked);
        assert_eq!(
            outcome.dominant_blocker.unwrap().code,
            "live_foreign_principal_authority"
        );
        assert_eq!(
            outcome.next_action.as_deref(),
            Some("wait_or_coordinate_with_current_principal")
        );
        assert!(outcome.recovery.is_none());
    }

    #[test]
    fn acquisition_coordinator_offers_reviewed_identity_reconciliation_without_launch() {
        let state = ready_state("principal:last30days", false);
        let outcome = plan_profile_acquisition(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-unproven",
            seal_key(),
        )
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::RecoveryAvailable);
        assert!(!outcome.automatic);
        assert_eq!(
            outcome.dominant_blocker.unwrap().code,
            "existing_session_profile_identity_unproven"
        );
        assert_eq!(
            outcome.recovery.unwrap().actions[0].action_type,
            MitigationActionType::ReconcileExactPrincipalProfileIdentity
        );
    }

    #[test]
    fn mitigation_registry_covers_every_plan_0137_fixture_recovery_class() {
        let fixtures = [
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-terminal-owner.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-odollo-contractor-portal.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-soylei-identity-inconsistent.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-soylei-legacy-principal.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-soylei-owner-binding-missing.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-soylei-owner-generation-mismatch.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-fictitious-browser-cdp.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-fictitious-odollo-ups.v1.json"),
            include_str!("../../../docs/dev/fixtures/profile-recovery/plan-0137-cdp-free-seeding-route.v1.json"),
        ];
        let registry = mitigation_action_registry();
        for encoded in fixtures {
            let fixture: Value = serde_json::from_str(encoded).unwrap();
            let recovery_class = fixture["expectedRecoveryClass"].as_str().unwrap();
            assert!(
                registry
                    .iter()
                    .any(|descriptor| descriptor.recovery_class == recovery_class),
                "missing registry action for {recovery_class}"
            );
        }
    }

    #[test]
    fn mitigation_dominance_keeps_live_foreign_authority_above_recoverable_defects() {
        assert_eq!(
            dominant_profile_blocker([
                "expired_ownerless_lease",
                "runtime_owner_principal_binding_missing",
                "live_foreign_principal_authority",
            ])
            .as_deref(),
            Some("live_foreign_principal_authority")
        );
    }

    #[test]
    fn mitigation_registry_classifies_every_dominant_blocker_with_exact_scope() {
        let registry = mitigation_action_registry();
        for blocker in profile_blocker_dominance_order() {
            if *blocker == "live_foreign_principal_authority" {
                continue;
            }
            let descriptors = registry
                .iter()
                .filter(|descriptor| descriptor.blocker_codes.iter().any(|code| code == blocker))
                .collect::<Vec<_>>();
            assert!(!descriptors.is_empty(), "actionless blocker: {blocker}");
            assert!(descriptors.iter().all(|descriptor| {
                descriptor.effect_authority == RecoveryEffectAuthority::ExactProfileGraph
                    && !descriptor.executor_action.is_empty()
                    && !descriptor.preconditions.is_empty()
                    && !descriptor.compensation.is_empty()
            }));
        }
    }

    #[test]
    fn terminal_owner_plan_is_sealed_deterministic_and_zero_effect() {
        let state = state();
        let before = state.clone();
        let first = plan_terminal_owner_recovery(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-1",
            seal_key(),
        )
        .unwrap();
        let replay = plan_terminal_owner_recovery(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-1",
            seal_key(),
        )
        .unwrap();

        assert_eq!(state, before);
        assert_eq!(first, replay);
        assert_eq!(first.state, ProfileAcquisitionState::RecoveryAvailable);
        let plan = first.recovery.unwrap();
        assert_eq!(plan.schema_version, PROFILE_RECOVERY_PLAN_SCHEMA_V1);
        assert_eq!(plan.service_state_revision, 0);
        assert_eq!(plan.runtime_owner_revision, 55);
        assert_eq!(plan.identities.lifecycle_owner_generation, 55);
        assert_eq!(
            plan.identities.durable_browser_id,
            "session:durable-browser"
        );
        assert_eq!(
            plan.identities.daemon_session_route,
            "handoff-a79ef2887412addf"
        );
        assert_eq!(plan.integrity_seal.len(), 71);
        assert!(plan.integrity_seal.starts_with("sha256:"));
        assert_eq!(plan.actions.len(), 1);
        assert_eq!(
            plan.actions[0].action_type,
            MitigationActionType::SupersedeTerminalOwner
        );
    }

    #[test]
    fn ready_owner_with_proven_absent_runtime_gets_preserving_repair_plan() {
        let mut state = state();
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let lifecycle = registry_fixture.lifecycle_rows.values_mut().next().unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence = vec![
            "service_reconcile_process_group_absent:14768".to_string(),
            "service_reconcile_profile_lock_absent".to_string(),
        ];
        drop(registry_fixture);
        let before = state.clone();

        let outcome = plan_terminal_owner_recovery(
            &state,
            intent(),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "request-ready-owner-missing-runtime",
            seal_key(),
        )
        .unwrap();

        assert_eq!(state, before);
        assert_eq!(outcome.state, ProfileAcquisitionState::RecoveryAvailable);
        let plan = outcome.recovery.unwrap();
        assert_eq!(
            plan.actions[0].action_type,
            MitigationActionType::SupersedeInertOwner
        );
        assert!(plan
            .evidence
            .iter()
            .any(|evidence| { evidence.code == "service_reconcile_process_group_absent:14768" }));
        assert!(plan
            .evidence
            .iter()
            .any(|evidence| { evidence.code == "service_reconcile_profile_lock_absent" }));
    }

    #[tokio::test]
    async fn ready_inert_owner_repair_launches_once_and_replays_without_effect() {
        let mut initial = state();
        let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
            &mut initial.runtime_owner_registry,
        );
        let lifecycle = registry_fixture.lifecycle_rows.values_mut().next().unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence = vec![
            "service_reconcile_process_group_absent:14768".to_string(),
            "service_reconcile_profile_lock_absent".to_string(),
        ];
        drop(registry_fixture);
        let repository = MemoryRepository::new(initial);
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "request-ready-inert-apply",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        let attempts = std::cell::Cell::new(0);
        let profile_root = std::path::PathBuf::from("/tmp/agent-browser-p137/recovery-contract");

        let first = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-09-10T12:01:00Z",
            seal_key(),
            |_| async {
                attempts.set(attempts.get() + 1);
                let authority = RuntimeLifecycleAuthority::new(&repository);
                let binding = authority.register_managed_lane(ManagedLaneRegistration {
                    logical_browser_id: "session:ready-inert-replacement".to_string(),
                    profile_root,
                    daemon_session_route: "ready-inert-replacement-route".to_string(),
                    process_group_id: Some(14769),
                    process_identity: crate::process_identity::RecordedProcessIdentity {
                        pid: 14769,
                        start_token: "linux:boot:14769".to_string(),
                        executable_path: Some("/opt/agent-browser/chrome".to_string()),
                        browser_family: Some("chrome".to_string()),
                    },
                    browser_family: "chrome".to_string(),
                    cdp_endpoint: "ws://127.0.0.1:14769/devtools/browser/ready-inert-replacement"
                        .to_string(),
                    target_ids: vec!["facebook".to_string()],
                })?;
                repository.mutate(|state| {
                    state
                        .runtime_owner_registry
                        .bind_principal_authority(
                            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                                principal_id: "principal:last30days".to_string(),
                                profile_id: "last30days-facebook".to_string(),
                                profile_identity_digest: binding
                                    .claim
                                    .profile_identity_digest
                                    .clone(),
                                capability_id: "capability:test".to_string(),
                                provenance: ServicePrincipalProvenance::RegisteredCapability,
                                owner_generation: binding.claim.owner_generation,
                            },
                        )
                        .map_err(|error| format!("{error:?}"))?;
                    Ok(())
                })?;
                Ok(ProfileAcquisitionRetryResult {
                    browser_id: binding.claim.logical_browser_id,
                    daemon_session_route: binding.claim.daemon_session_route,
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(attempts.get(), 1);
        assert!(!first.replayed);
        assert_eq!(first.receipt.terminal_result, "applied");
        assert_eq!(first.receipt.browser_id, "session:ready-inert-replacement");

        let replay = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-09-10T12:02:00Z",
            seal_key(),
            |_| async { panic!("completed ready-inert repair must not launch twice") },
        )
        .await
        .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.receipt, first.receipt);
        assert_eq!(attempts.get(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bill_combined_stale_route_lock_and_references_repair_once_with_auth_intact() {
        let profile_root = std::env::temp_dir().join(format!(
            "agent-browser-p161-bill-combined-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&profile_root).unwrap();
        let lock_path = profile_root.join("SingletonLock");
        std::os::unix::fs::symlink("host-4294967295", &lock_path).unwrap();
        let mut initial = state();
        let profile = initial.profiles.get_mut("last30days-facebook").unwrap();
        profile.user_data_dir = Some(profile_root.to_string_lossy().to_string());
        profile.authenticated_service_ids = vec!["bill".to_string()];
        let profile_identity_digest = recovery_profile_identity_digest(profile).unwrap();
        let mut owner = crate::runtime_owner_transfer::edit_registry_fixture(
            &mut initial.runtime_owner_registry,
        )
        .owner_records
        .pop_first()
        .unwrap()
        .1;
        owner.profile_identity_digest = profile_identity_digest.clone();
        crate::runtime_owner_transfer::edit_registry_fixture(&mut initial.runtime_owner_registry)
            .owner_records
            .insert(profile_identity_digest.clone(), owner);
        let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
            &mut initial.runtime_owner_registry,
        );
        let lifecycle = registry_fixture.lifecycle_rows.values_mut().next().unwrap();
        lifecycle.profile_identity_digest = profile_identity_digest;
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence =
            vec!["service_reconcile_process_group_absent:4294967295".to_string()];
        drop(registry_fixture);
        initial.browsers.insert(
            "session:durable-browser".to_string(),
            BrowserProcess {
                id: "session:durable-browser".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                active_session_ids: vec!["stale-session".to_string()],
                ..BrowserProcess::default()
            },
        );
        initial.sessions.insert(
            "stale-session".to_string(),
            BrowserSession {
                id: "stale-session".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                browser_ids: vec!["session:durable-browser".to_string()],
                tab_ids: vec!["stale-tab".to_string()],
                ..BrowserSession::default()
            },
        );
        initial.tabs.insert(
            "stale-tab".to_string(),
            BrowserTab {
                id: "stale-tab".to_string(),
                browser_id: "session:durable-browser".to_string(),
                owner_session_id: Some("stale-session".to_string()),
                ..BrowserTab::default()
            },
        );
        initial.browsers.insert(
            "peer-browser".to_string(),
            BrowserProcess {
                id: "peer-browser".to_string(),
                profile_id: Some("peer-profile".to_string()),
                pid: Some(2121),
                ..BrowserProcess::default()
            },
        );
        let repository = MemoryRepository::new(initial);
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "request-bill-combined",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        let attempts = std::cell::Cell::new(0);

        let outcome = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-09-10T12:01:00Z",
            seal_key(),
            |_| async {
                attempts.set(attempts.get() + 1);
                std::fs::remove_file(&lock_path).unwrap();
                let authority = RuntimeLifecycleAuthority::new(&repository);
                let binding = authority.register_managed_lane(ManagedLaneRegistration {
                    logical_browser_id: "session:bill-replacement".to_string(),
                    profile_root: profile_root.clone(),
                    daemon_session_route: "bill-replacement-route".to_string(),
                    process_group_id: Some(4300),
                    process_identity: crate::process_identity::RecordedProcessIdentity {
                        pid: 4300,
                        start_token: "linux:boot:4300".to_string(),
                        executable_path: Some("/opt/agent-browser/chrome".to_string()),
                        browser_family: Some("chrome".to_string()),
                    },
                    browser_family: "chrome".to_string(),
                    cdp_endpoint: "ws://127.0.0.1:4300/devtools/browser/bill".to_string(),
                    target_ids: vec!["bill".to_string()],
                })?;
                repository.mutate(|state| {
                    state
                        .runtime_owner_registry
                        .bind_principal_authority(
                            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                                principal_id: "principal:last30days".to_string(),
                                profile_id: "last30days-facebook".to_string(),
                                profile_identity_digest: binding
                                    .claim
                                    .profile_identity_digest
                                    .clone(),
                                capability_id: "capability:test".to_string(),
                                provenance: ServicePrincipalProvenance::RegisteredCapability,
                                owner_generation: binding.claim.owner_generation,
                            },
                        )
                        .map_err(|error| format!("{error:?}"))?;
                    Ok(())
                })?;
                Ok(ProfileAcquisitionRetryResult {
                    browser_id: binding.claim.logical_browser_id,
                    daemon_session_route: binding.claim.daemon_session_route,
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(attempts.get(), 1);
        assert_eq!(outcome.receipt.terminal_result, "applied");
        let build_identity = outcome.receipt.producer_build_identity.as_ref().unwrap();
        assert!(build_identity.get("sourceRevision").is_some());
        assert!(build_identity.get("binarySha256").is_some());
        assert!(build_identity.get("supportGenerationId").is_some());
        let current = repository.load_snapshot().unwrap();
        assert_eq!(
            current.profiles["last30days-facebook"].authenticated_service_ids,
            vec!["bill"]
        );
        assert!(!current.browsers.contains_key("session:durable-browser"));
        assert!(!current.sessions.contains_key("stale-session"));
        assert!(!current.tabs.contains_key("stale-tab"));
        assert!(current.browsers.contains_key("peer-browser"));
        assert!(std::fs::symlink_metadata(&lock_path).is_err());
        std::fs::remove_dir(&profile_root).unwrap();
    }

    #[tokio::test]
    async fn ready_inert_owner_repair_refuses_new_browser_before_launch() {
        let mut initial = state();
        let mut registry_fixture = crate::runtime_owner_transfer::edit_registry_fixture(
            &mut initial.runtime_owner_registry,
        );
        let lifecycle = registry_fixture.lifecycle_rows.values_mut().next().unwrap();
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence = vec![
            "service_reconcile_process_group_absent:14768".to_string(),
            "service_reconcile_profile_lock_absent".to_string(),
        ];
        drop(registry_fixture);
        let repository = MemoryRepository::new(initial);
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "request-ready-inert-stale",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        repository
            .mutate(|state| {
                state.browsers.insert(
                    plan.identities.durable_browser_id.clone(),
                    BrowserProcess {
                        id: plan.identities.durable_browser_id.clone(),
                        pid: Some(14770),
                        ..BrowserProcess::default()
                    },
                );
                Ok(())
            })
            .unwrap();
        let attempts = std::cell::Cell::new(0);

        let error = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-09-10T12:01:00Z",
            seal_key(),
            |_| async {
                attempts.set(attempts.get() + 1);
                Err("must not launch".to_string())
            },
        )
        .await
        .unwrap_err();

        assert_eq!(error, "profile_recovery_plan_stale");
        assert_eq!(attempts.get(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn ready_inert_owner_plan_seals_stale_lock_proof_without_removing_files() {
        let profile_root = std::env::temp_dir().join(format!(
            "agent-browser-p161-stale-lock-plan-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&profile_root).unwrap();
        let lock_path = profile_root.join("SingletonLock");
        std::os::unix::fs::symlink("host-4294967295", &lock_path).unwrap();
        let mut state = state();
        let profile = state.profiles.get_mut("last30days-facebook").unwrap();
        profile.user_data_dir = Some(profile_root.to_string_lossy().to_string());
        let profile_identity_digest = recovery_profile_identity_digest(profile).unwrap();
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let owner = registry_fixture.owner_records.values_mut().next().unwrap();
        owner.profile_identity_digest = profile_identity_digest.clone();
        drop(registry_fixture);
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let owner = registry_fixture.owner_records.pop_first().unwrap().1;
        registry_fixture
            .owner_records
            .insert(profile_identity_digest.clone(), owner);
        drop(registry_fixture);
        let mut registry_fixture =
            crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry);
        let lifecycle = registry_fixture.lifecycle_rows.values_mut().next().unwrap();
        lifecycle.profile_identity_digest = profile_identity_digest;
        lifecycle.lifecycle_state = RuntimeLaneLifecycleState::Ready;
        lifecycle.cleanup_obligation_state = CleanupObligationState::Owned;
        lifecycle.terminal_evidence =
            vec!["service_reconcile_process_group_absent:4294967295".to_string()];
        drop(registry_fixture);

        let outcome = plan_terminal_owner_recovery(
            &state,
            intent(),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "request-ready-inert-stale-lock",
            seal_key(),
        )
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::RecoveryAvailable);
        assert!(std::fs::symlink_metadata(&lock_path).is_ok());
        let plan = outcome.recovery.unwrap();
        assert!(plan.evidence.iter().any(|evidence| {
            evidence.code == "profile_repair_stale_lock_process_absent:4294967295"
        }));

        std::fs::remove_file(&lock_path).unwrap();
        std::fs::remove_dir(&profile_root).unwrap();
    }

    #[test]
    fn terminal_owner_plan_preserves_secondary_evidence_when_blocked() {
        let mut state = state();
        crate::runtime_owner_transfer::edit_registry_fixture(&mut state.runtime_owner_registry)
            .lifecycle_rows
            .values_mut()
            .next()
            .unwrap()
            .terminal_evidence = vec!["profile_lock_released".to_string()];

        let outcome = plan_terminal_owner_recovery(
            &state,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-2",
            seal_key(),
        )
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::Blocked);
        assert_eq!(
            outcome.dominant_blocker.unwrap().code,
            "terminal_owner_evidence_incomplete"
        );
        assert_eq!(outcome.evidence[0].code, "profile_lock_released");
        assert!(outcome.recovery.is_none());
    }

    #[tokio::test]
    async fn apply_retries_once_persists_receipt_and_replays_without_effect() {
        let mut reconciled_state = state();
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut reconciled_state.runtime_owner_registry,
        )
        .lifecycle_rows
        .values_mut()
        .next()
        .unwrap()
        .terminal_evidence = vec![
            "service_reconcile_process_group_absent:7136".to_string(),
            "service_reconcile_profile_lock_absent".to_string(),
        ];
        let repository = MemoryRepository::new(reconciled_state);
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-apply-1",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        let profile_root = std::path::PathBuf::from("/tmp/agent-browser-p137/recovery-contract");
        let first = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-08-28T12:01:00Z",
            seal_key(),
            |_| async {
                let authority = RuntimeLifecycleAuthority::new(&repository);
                let binding = authority.register_managed_lane(ManagedLaneRegistration {
                    logical_browser_id: "session:replacement-browser".to_string(),
                    profile_root,
                    daemon_session_route: "replacement-route".to_string(),
                    process_group_id: Some(7137),
                    process_identity: crate::process_identity::RecordedProcessIdentity {
                        pid: 7137,
                        start_token: "linux:boot:7137".to_string(),
                        executable_path: Some("/opt/agent-browser/chrome".to_string()),
                        browser_family: Some("chrome".to_string()),
                    },
                    browser_family: "chrome".to_string(),
                    cdp_endpoint: "ws://127.0.0.1:9731/devtools/browser/replacement".to_string(),
                    target_ids: vec!["facebook".to_string()],
                })?;
                repository.mutate(|state| {
                    state
                        .runtime_owner_registry
                        .bind_principal_authority(
                            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                                principal_id: "principal:last30days".to_string(),
                                profile_id: "last30days-facebook".to_string(),
                                profile_identity_digest: binding
                                    .claim
                                    .profile_identity_digest
                                    .clone(),
                                capability_id: "capability:test".to_string(),
                                provenance: ServicePrincipalProvenance::RegisteredCapability,
                                owner_generation: binding.claim.owner_generation,
                            },
                        )
                        .map_err(|error| format!("{error:?}"))?;
                    Ok(())
                })?;
                Ok(ProfileAcquisitionRetryResult {
                    browser_id: binding.claim.logical_browser_id,
                    daemon_session_route: binding.claim.daemon_session_route,
                })
            },
        )
        .await
        .unwrap();

        assert!(!first.replayed);
        assert_eq!(first.acquisition.state, ProfileAcquisitionState::Acquired);
        assert_eq!(first.receipt.terminal_result, "applied");
        assert_eq!(first.receipt.browser_id, "session:replacement-browser");
        assert_eq!(first.receipt.daemon_session_route, "replacement-route");
        let persisted = repository.load_snapshot().unwrap();
        assert_eq!(
            persisted
                .profile_recovery_receipts
                .get(&plan.recovery_id)
                .unwrap(),
            &first.receipt
        );
        let owner = persisted
            .runtime_owner_registry
            .owner(&plan.identities.profile_identity_digest)
            .unwrap();
        assert_eq!(owner.owner_generation, 56);
        assert_eq!(owner.browser_id, "session:replacement-browser");

        let replay = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-08-28T12:02:00Z",
            seal_key(),
            |_| async { panic!("receipt replay must not retry acquisition") },
        )
        .await
        .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.receipt, first.receipt);
    }

    #[tokio::test]
    async fn coordinator_auto_applies_only_conclusive_terminal_recovery_and_retries_once() {
        let repository = MemoryRepository::new(state());
        let profile_root = std::path::PathBuf::from("/tmp/agent-browser-p137/recovery-contract");
        let outcome = coordinate_profile_acquisition(
            &repository,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-coordinate-1",
            seal_key(),
            AcquisitionRecoveryPolicy::AutoApplyConclusive,
            |_| async {
                let authority = RuntimeLifecycleAuthority::new(&repository);
                let binding = authority.register_managed_lane(ManagedLaneRegistration {
                    logical_browser_id: "session:coordinator-browser".to_string(),
                    profile_root,
                    daemon_session_route: "coordinator-route".to_string(),
                    process_group_id: Some(8137),
                    process_identity: crate::process_identity::RecordedProcessIdentity {
                        pid: 8137,
                        start_token: "linux:boot:8137".to_string(),
                        executable_path: Some("/opt/agent-browser/chrome".to_string()),
                        browser_family: Some("chrome".to_string()),
                    },
                    browser_family: "chrome".to_string(),
                    cdp_endpoint: "ws://127.0.0.1:9831/devtools/browser/replacement".to_string(),
                    target_ids: vec!["facebook".to_string()],
                })?;
                repository.mutate(|state| {
                    state
                        .runtime_owner_registry
                        .bind_principal_authority(
                            crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                                principal_id: "principal:last30days".to_string(),
                                profile_id: "last30days-facebook".to_string(),
                                profile_identity_digest: binding
                                    .claim
                                    .profile_identity_digest
                                    .clone(),
                                capability_id: "capability:test".to_string(),
                                provenance: ServicePrincipalProvenance::RegisteredCapability,
                                owner_generation: binding.claim.owner_generation,
                            },
                        )
                        .map_err(|error| format!("{error:?}"))?;
                    Ok(())
                })?;
                Ok(ProfileAcquisitionRetryResult {
                    browser_id: binding.claim.logical_browser_id,
                    daemon_session_route: binding.claim.daemon_session_route,
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(outcome.state, ProfileAcquisitionState::Acquired);
        assert!(outcome.automatic);
        assert_eq!(
            outcome.browser_id.as_deref(),
            Some("session:coordinator-browser")
        );
        assert_eq!(
            repository
                .load_snapshot()
                .unwrap()
                .profile_recovery_receipts
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn coordinator_registers_an_initial_owner_for_an_uncontested_profile() {
        let mut initial = state();
        initial.runtime_owner_registry = RuntimeOwnerRegistry::default();
        let repository = MemoryRepository::new(initial);
        let profile_root = std::path::PathBuf::from("/tmp/agent-browser-p137/recovery-contract");
        let retries = std::cell::Cell::new(0);

        let outcome = coordinate_profile_acquisition(
            &repository,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-initial-owner-1",
            seal_key(),
            AcquisitionRecoveryPolicy::AutoApplyConclusive,
            |_| async {
                retries.set(retries.get() + 1);
                let authority = RuntimeLifecycleAuthority::new(&repository);
                let binding = authority.register_managed_lane(ManagedLaneRegistration {
                    logical_browser_id: "session:initial-browser".to_string(),
                    profile_root,
                    daemon_session_route: "initial-route".to_string(),
                    process_group_id: Some(9137),
                    process_identity: crate::process_identity::RecordedProcessIdentity {
                        pid: 9137,
                        start_token: "linux:boot:9137".to_string(),
                        executable_path: Some("/opt/agent-browser/chrome".to_string()),
                        browser_family: Some("chrome".to_string()),
                    },
                    browser_family: "chrome".to_string(),
                    cdp_endpoint: "ws://127.0.0.1:9931/devtools/browser/initial".to_string(),
                    target_ids: vec!["facebook".to_string()],
                })?;
                repository.mutate(|state| {
                    state.browsers.insert(
                        binding.claim.logical_browser_id.clone(),
                        BrowserProcess {
                            id: binding.claim.logical_browser_id.clone(),
                            pid: Some(9137),
                            ..BrowserProcess::default()
                        },
                    );
                    state.runtime_owner_registry.bind_principal_authority(
                        crate::runtime_owner_transfer::RuntimeOwnerPrincipalBinding {
                            principal_id: "principal:last30days".to_string(),
                            profile_id: "last30days-facebook".to_string(),
                            profile_identity_digest: binding.claim.profile_identity_digest.clone(),
                            capability_id: "capability:test".to_string(),
                            provenance: crate::native::service_principal::ServicePrincipalProvenance::RegisteredCapability,
                            owner_generation: binding.claim.owner_generation,
                        },
                    )
                    .map_err(|error| format!("{:?}", error.code))?;
                    Ok(())
                })?;
                Ok(ProfileAcquisitionRetryResult {
                    browser_id: binding.claim.logical_browser_id,
                    daemon_session_route: binding.claim.daemon_session_route,
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(retries.get(), 1);
        assert_eq!(outcome.state, ProfileAcquisitionState::Acquired);
        assert!(outcome.automatic);
        assert_eq!(
            outcome.browser_id.as_deref(),
            Some("session:initial-browser")
        );
        assert!(outcome
            .evidence
            .iter()
            .any(|item| item.code == "initial_owner_registered"));
    }

    #[test]
    fn atomic_profile_claim_refuses_current_foreign_owner() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };

        let mut initial = ready_state("principal:foreign", true);
        let capability = "last30days-profile-acquisition-capability-with-sufficient-length";
        register_profile_capability(
            &mut initial.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:last30days".to_string(),
                display_name: Some("Last30days".to_string()),
                profile_id: "last30days-facebook".to_string(),
                registered_at: Some("2026-08-28T12:00:00Z".to_string()),
                registered_by: Some("test".to_string()),
            },
            capability,
        )
        .unwrap();
        let repository = MemoryRepository::new(initial);

        let error = acquire_profile_claim_for_intent(
            &repository,
            capability,
            &intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "2026-08-28T12:05:00Z",
            "foreign-owner-acquire",
            seal_key(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            "profile_acquisition_preflight_live_foreign_principal_authority: blocker=live_foreign_principal_authority"
        );
        assert!(repository
            .load_snapshot()
            .unwrap()
            .lease_authority()
            .current_claim(
                &agent_browser_lease_authority::LeaseResourceKey::profile("last30days-facebook"),
                "2026-08-28T12:00:00Z"
            )
            .is_none());
    }

    #[test]
    fn reviewed_recovery_does_not_create_an_active_claim() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };

        let mut initial = ready_state("principal:last30days", false);
        let capability = "last30days-profile-acquisition-capability-with-sufficient-length";
        register_profile_capability(
            &mut initial.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:last30days".to_string(),
                display_name: Some("Last30days".to_string()),
                profile_id: "last30days-facebook".to_string(),
                registered_at: Some("2026-08-28T12:00:00Z".to_string()),
                registered_by: Some("test".to_string()),
            },
            capability,
        )
        .unwrap();
        let repository = MemoryRepository::new(initial);

        let error = acquire_profile_claim_for_intent(
            &repository,
            capability,
            &intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "2026-08-28T12:05:00Z",
            "reviewed-recovery-acquire",
            seal_key(),
        )
        .unwrap_err();

        assert_eq!(
            error,
            "profile_acquisition_preflight_existing_session_profile_identity_unproven: blocker=existing_session_profile_identity_unproven"
        );
        assert!(repository
            .load_snapshot()
            .unwrap()
            .lease_authority()
            .current_claim(
                &agent_browser_lease_authority::LeaseResourceKey::profile("last30days-facebook"),
                "2026-08-28T12:00:00Z"
            )
            .is_none());
    }

    #[test]
    fn completed_acquisition_replay_precedes_new_foreign_owner_preflight() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };

        let capability = "last30days-profile-acquisition-capability-with-sufficient-length";
        let mut initial = state();
        initial.runtime_owner_registry = RuntimeOwnerRegistry::default();
        register_profile_capability(
            &mut initial.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:last30days".to_string(),
                display_name: Some("Last30days".to_string()),
                profile_id: "last30days-facebook".to_string(),
                registered_at: Some("2026-08-28T12:00:00Z".to_string()),
                registered_by: Some("test".to_string()),
            },
            capability,
        )
        .unwrap();
        let repository = MemoryRepository::new(initial);
        let first = acquire_profile_claim_for_intent(
            &repository,
            capability,
            &intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "2026-08-28T12:05:00Z",
            "stable-acquisition-operation",
            seal_key(),
        )
        .unwrap();
        assert!(first.claim.is_some());

        let foreign = ready_state("principal:foreign", true);
        repository
            .mutate(|state| {
                state.runtime_owner_registry = foreign.runtime_owner_registry.clone();
                state.browsers = foreign.browsers.clone();
                Ok(())
            })
            .unwrap();

        let replayed = replay_profile_claim_for_intent(
            &repository,
            capability,
            &intent(),
            "2026-08-28T12:10:00Z",
            "2026-08-28T12:15:00Z",
            "stable-acquisition-operation",
        )
        .unwrap()
        .unwrap();

        assert!(replayed.replayed);
        assert!(replayed.claim.is_none());
        assert_eq!(replayed.receipt, first.receipt);
        let current_outcome = plan_profile_acquisition(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-08-28T12:10:00Z",
            "2026-08-28T12:15:00Z",
            "stable-acquisition-operation",
            seal_key(),
        )
        .unwrap();
        let response = profile_acquisition_response(current_outcome, Some(replayed), None);
        assert_eq!(response["outcome"]["state"], "blocked");
        assert!(response.get("leaseAcquisitionReceipt").is_some());
        assert!(response.get("leaseClaim").is_none());
        assert!(response.get("leaseEffectAuthorization").is_none());
    }

    #[tokio::test]
    async fn stale_plan_fails_before_retry_effect() {
        let repository = MemoryRepository::new(state());
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-stale-1",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        repository
            .mutate(|state| {
                crate::runtime_owner_transfer::edit_registry_fixture(
                    &mut state.runtime_owner_registry,
                )
                .registry_revision += 1;
                Ok(())
            })
            .unwrap();
        let retries = std::cell::Cell::new(0);

        let error = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-08-28T12:01:00Z",
            seal_key(),
            |_| async {
                retries.set(retries.get() + 1);
                Err("must not run".to_string())
            },
        )
        .await
        .unwrap_err();

        assert_eq!(error, "profile_recovery_plan_stale");
        assert_eq!(retries.get(), 0);
        assert!(repository
            .load_snapshot()
            .unwrap()
            .profile_recovery_receipts
            .is_empty());
    }

    #[tokio::test]
    async fn unrelated_service_envelope_revision_does_not_stale_exact_profile_plan() {
        let repository = MemoryRepository::new(state());
        let plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-control-plane-revision",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        repository
            .mutate(|state| {
                state.state_revision += 1;
                Ok(())
            })
            .unwrap();

        let error = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-08-28T12:01:00Z",
            seal_key(),
            |_| async { Err("profile_launch_reached".to_string()) },
        )
        .await
        .unwrap_err();

        assert_eq!(error, "profile_launch_reached");
    }

    #[tokio::test]
    async fn altered_seal_fails_before_retry_effect() {
        let repository = MemoryRepository::new(state());
        let mut plan = plan_terminal_owner_recovery(
            &repository.load_snapshot().unwrap(),
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-seal-1",
            seal_key(),
        )
        .unwrap()
        .recovery
        .unwrap();
        plan.identities.daemon_session_route = "tampered-route".to_string();

        let error = apply_terminal_owner_recovery(
            &repository,
            &plan,
            "2026-08-28T12:01:00Z",
            seal_key(),
            |_| async { panic!("invalid seal must fail before retry") },
        )
        .await
        .unwrap_err();

        assert_eq!(error, "profile_recovery_plan_integrity_mismatch");
    }

    #[test]
    fn live_process_or_active_profile_lease_blocks_recovery_planning() {
        let mut live_process = state();
        live_process.browsers.insert(
            "session:durable-browser".to_string(),
            BrowserProcess {
                id: "session:durable-browser".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                pid: Some(9137),
                ..BrowserProcess::default()
            },
        );
        let live_outcome = plan_terminal_owner_recovery(
            &live_process,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-live-1",
            seal_key(),
        )
        .unwrap();
        assert_eq!(live_outcome.state, ProfileAcquisitionState::Blocked);

        let mut active_lease = state();
        active_lease.sessions.insert(
            "foreign-session".to_string(),
            BrowserSession {
                id: "foreign-session".to_string(),
                principal_id: Some("principal:foreign".to_string()),
                profile_id: Some("last30days-facebook".to_string()),
                lease: LeaseState::Exclusive,
                ..BrowserSession::default()
            },
        );
        let lease_outcome = plan_terminal_owner_recovery(
            &active_lease,
            intent(),
            "2026-08-28T12:00:00Z",
            "2026-08-28T12:05:00Z",
            "request-lease-1",
            seal_key(),
        )
        .unwrap();
        assert_eq!(lease_outcome.state, ProfileAcquisitionState::Blocked);
    }

    #[tokio::test]
    async fn sqlite_remedy_targeted_reset_checks_occupancy_before_fresh_authorized_claim() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };

        // Use a unique absent path. No profile files or Chrome processes are
        // created by this provider-free occupancy and authorization fixture.
        let profile_path =
            std::env::temp_dir().join(format!("sqlite-remedy-profile-{}", uuid::Uuid::new_v4()));
        let mut current = state_for_profile_path(profile_path.to_str().unwrap());
        let intent = intent();
        let capability = std::str::from_utf8(seal_key()).unwrap();
        let reset_time = "2026-08-28T12:00:00Z";
        let expires = "2026-08-28T12:05:00Z";
        let apply_time = "2026-08-28T12:01:00Z";
        register_profile_capability(
            &mut current.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: intent.principal_id.clone(),
                display_name: None,
                profile_id: intent.profile_id.clone(),
                registered_at: Some(reset_time.into()),
                registered_by: Some("test".into()),
            },
            capability,
        )
        .unwrap();
        let authority = current
            .authenticate_profile_capability(capability, Some(&intent.profile_id))
            .unwrap();
        let occupied = BrowserProcess {
            id: "session:durable-browser".into(),
            profile_id: Some(intent.profile_id.clone()),
            pid: Some(9137),
            ..Default::default()
        };
        current
            .browsers
            .insert(occupied.id.clone(), occupied.clone());
        let plan = |state: &ServiceState| {
            plan_profile_reset(
                state,
                &authority,
                ProfileResetScope::Runtime,
                None,
                reset_time,
                expires,
                "fresh-after-verified-reconstruction",
                seal_key(),
            )
        };
        assert_eq!(
            plan(&current).unwrap_err(),
            "profile_reset_runtime_custody_ambiguous"
        );

        current.browsers.remove(&occupied.id);
        let reset = plan(&current).unwrap();
        let repository = MemoryRepository::new(current);
        repository
            .mutate(|state| {
                state.browsers.insert(occupied.id.clone(), occupied.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(
            apply_profile_reset(&repository, &reset, apply_time, seal_key()).unwrap_err(),
            "profile_reset_plan_stale"
        );
        assert!(repository
            .load_snapshot()
            .unwrap()
            .browsers
            .contains_key(&occupied.id));
        repository
            .mutate(|state| {
                state.browsers.remove(&occupied.id);
                Ok(())
            })
            .unwrap();
        let (receipt, replayed) =
            apply_profile_reset(&repository, &reset, apply_time, seal_key()).unwrap();
        assert_eq!(receipt.profile_id, intent.profile_id);
        assert!(!replayed);
        let effect_calls = std::cell::Cell::new(0);
        let outcome = coordinate_profile_acquisition(
            &repository,
            intent.clone(),
            apply_time,
            expires,
            "fresh-authorized-acquisition",
            seal_key(),
            AcquisitionRecoveryPolicy::AutoApplyConclusive,
            |authorized_intent| {
                let repository = &repository;
                let authority = &authority;
                let effect_calls = &effect_calls;
                async move {
                    effect_calls.set(effect_calls.get() + 1);
                    assert_eq!(authorized_intent.profile_id, authority.profile_id);
                    assert_eq!(authorized_intent.principal_id, authority.principal_id);
                    let binding = RuntimeLifecycleAuthority::new(repository)
                        .register_managed_lane(ManagedLaneRegistration {
                            logical_browser_id: "session:sqlite-remedy-fresh".into(),
                            profile_root: profile_path,
                            daemon_session_route: "sqlite-remedy-fresh".into(),
                            process_group_id: Some(8137),
                            process_identity: crate::process_identity::RecordedProcessIdentity {
                                pid: 8137,
                                start_token: "linux:boot:8137".into(),
                                executable_path: Some("/opt/agent-browser/chrome".into()),
                                browser_family: Some("chrome".into()),
                            },
                            browser_family: "chrome".into(),
                            cdp_endpoint: "ws://127.0.0.1:9831/devtools/browser/replacement".into(),
                            target_ids: vec!["facebook".into()],
                        })?;
                    repository.mutate(|state| {
                        state.sessions.insert(
                            binding.claim.daemon_session_route.clone(),
                            BrowserSession {
                                id: binding.claim.daemon_session_route.clone(),
                                browser_ids: vec![binding.claim.logical_browser_id.clone()],
                                profile_id: Some(authority.profile_id.clone()),
                                ..Default::default()
                            },
                        );
                        Ok(())
                    })?;
                    bind_acquired_profile_principal(
                        repository,
                        authority,
                        &binding.claim.daemon_session_route,
                    )?;
                    Ok(ProfileAcquisitionRetryResult {
                        browser_id: binding.claim.logical_browser_id,
                        daemon_session_route: binding.claim.daemon_session_route,
                    })
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome.state, ProfileAcquisitionState::Acquired);
        assert_eq!(effect_calls.get(), 1);
    }

    #[test]
    fn profile_reset_plan_requires_reliable_deadline_authority() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };
        let mut initial = state();
        let profile = initial.profiles.get_mut("last30days-facebook").unwrap();
        profile.target_service_ids = vec!["qbo".into()];
        profile.authenticated_service_ids = vec!["qbo".into()];
        let capability = "synthetic-deadline-authority-capability-at-least-thirty-two-bytes";
        register_profile_capability(
            &mut initial.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:last30days".into(),
                display_name: None,
                profile_id: "last30days-facebook".into(),
                registered_at: Some("2026-09-10T12:00:00Z".into()),
                registered_by: Some("test".into()),
            },
            capability,
        )
        .unwrap();
        let _time = crate::connection::stable_time::Fixture::set(Err(
            "stable_time_client_start_failed".into(),
        ));
        let result = plan_profile_reset_command(&json!({
            "action":"service_profile_reset_plan", "serviceState":initial,
            "profileId":"last30days-facebook", "profileCapability":capability,
            "scope":"authentication", "targetServiceId":"qbo", "idempotencyKey":"time-qualified-reset",
        }));
        assert!(
            matches!(&result, Err(error) if error.contains("stable_time_client_start_failed")),
            "deadline planning must preserve the actual reliable-time client refusal"
        );
    }

    #[test]
    fn profile_reset_apply_uses_service_deadline_instead_of_guest_utc() {
        use crate::native::service_principal::{
            register_profile_capability, ServicePrincipalRegistrationRequest,
        };
        let env = crate::test_utils::EnvGuard::new(&[
            "HOME",
            "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME",
            "AGENT_BROWSER_HOME",
            "AGENT_BROWSER_SOCKET_DIR",
        ]);
        let directory =
            std::env::temp_dir().join(format!("ab-profile-time-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        env.set("HOME", directory.to_str().unwrap());
        env.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        env.set(
            "AGENT_BROWSER_HOME",
            directory.join("agent-home").to_str().unwrap(),
        );
        env.set(
            "AGENT_BROWSER_SOCKET_DIR",
            directory.join("s").to_str().unwrap(),
        );
        let mut initial = state();
        let profile = initial.profiles.get_mut("last30days-facebook").unwrap();
        profile.target_service_ids = vec!["qbo".into()];
        profile.authenticated_service_ids = vec!["qbo".into()];
        let capability = "synthetic-profile-apply-deadline-capability-at-least-thirty-two-bytes";
        register_profile_capability(
            &mut initial.service_principals,
            ServicePrincipalRegistrationRequest {
                principal_id: "principal:last30days".into(),
                display_name: None,
                profile_id: "last30days-facebook".into(),
                registered_at: Some("2026-01-01T00:00:00Z".into()),
                registered_by: Some("test".into()),
            },
            capability,
        )
        .unwrap();
        let repository = LockedServiceStateRepository::default_json().unwrap();
        repository
            .mutate(|current| {
                *current = initial.clone();
                Ok(())
            })
            .unwrap();
        let _time = crate::connection::stable_time::Fixture::set(Ok(
            crate::connection::stable_time::fixture_stamp(1_767_225_600_000),
        ));
        let planned = plan_profile_reset_command(&json!({
            "action":"service_profile_reset_plan", "profileId":"last30days-facebook",
            "profileCapability":capability, "scope":"authentication", "targetServiceId":"qbo",
            "expiresAt":"2026-01-01T00:05:00Z", "idempotencyKey":"qualified-apply",
        }))
        .unwrap();
        let apply = json!({
            "action":"service_profile_reset_apply", "profileId":"last30days-facebook",
            "profileCapability":capability, "plan":planned["plan"],
        });
        {
            let mut overlap = crate::connection::stable_time::fixture_stamp(1_767_225_900_000);
            overlap.earliest_utc_ns -= 1_000_000;
            overlap.latest_utc_ns += 1_000_000;
            let _overlap = crate::connection::stable_time::Fixture::set(Ok(overlap));
            assert_eq!(
                apply_profile_reset_command(&apply).unwrap_err(),
                "profile_reset_time_uncertain"
            );
        }
        {
            let _expired = crate::connection::stable_time::Fixture::set(Ok(
                crate::connection::stable_time::fixture_stamp(1_767_225_960_000),
            ));
            assert_eq!(
                apply_profile_reset_command(&apply).unwrap_err(),
                "profile_reset_plan_expired"
            );
        }
        {
            let _outage = crate::connection::stable_time::Fixture::set(Err(
                "stable_time_client_start_failed".into(),
            ));
            let error = apply_profile_reset_command(&apply).unwrap_err();
            assert!(error.starts_with("profile_reset_time_unavailable:"));
            assert!(error.contains("stable_time_client_start_failed"));
        }
        let applied = apply_profile_reset_command(&apply);
        let replay = if applied.is_ok() {
            let _outage = crate::connection::stable_time::Fixture::set(Err(
                "stable_time_client_start_failed".into(),
            ));
            Some(apply_profile_reset_command(&apply))
        } else {
            None
        };
        drop(repository);
        crate::test_utils::remove_owned_fixture_dir(&directory).unwrap();
        assert!(
            applied.is_ok(),
            "qualified admission is before expiry regardless of guest UTC: {:?}",
            applied.as_ref().err()
        );
        let replay = replay.unwrap().unwrap();
        assert_eq!(replay["replayed"], true);
        assert_eq!(replay["receipt"], applied.unwrap()["receipt"]);
    }

    #[test]
    fn authentication_reset_changes_only_selected_target_and_replays() {
        let mut initial = state();
        let profile = initial.profiles.get_mut("last30days-facebook").unwrap();
        profile.target_service_ids = vec!["qbo".to_string(), "bill".to_string()];
        profile.authenticated_service_ids = vec!["qbo".to_string(), "bill".to_string()];
        profile.target_readiness = vec![
            ProfileTargetReadiness {
                target_service_id: "qbo".to_string(),
                state: ProfileReadinessState::Fresh,
                evidence: "bounded_probe".to_string(),
                recommended_action: "use_profile".to_string(),
                last_verified_at: Some("2026-09-10T11:55:00Z".to_string()),
                ..ProfileTargetReadiness::default()
            },
            ProfileTargetReadiness {
                target_service_id: "bill".to_string(),
                state: ProfileReadinessState::Fresh,
                evidence: "bounded_probe".to_string(),
                recommended_action: "use_profile".to_string(),
                last_verified_at: Some("2026-09-10T11:55:00Z".to_string()),
                ..ProfileTargetReadiness::default()
            },
        ];
        let plan = plan_profile_reset(
            &initial,
            &authority(),
            ProfileResetScope::Authentication,
            Some("qbo".to_string()),
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "reset-qbo-1",
            seal_key(),
        )
        .unwrap();
        let repository = MemoryRepository::new(initial);

        let (receipt, replayed) =
            apply_profile_reset(&repository, &plan, "2026-09-10T12:01:00Z", seal_key()).unwrap();

        assert!(!replayed);
        assert!(!receipt.browser_cookies_erased);
        assert!(receipt
            .producer_build_identity
            .get("sourceRevision")
            .is_some());
        assert_eq!(
            receipt.seeding_handoff.as_ref().unwrap()["targetServiceId"],
            "qbo"
        );
        let current = repository.load_snapshot().unwrap();
        let profile = &current.profiles["last30days-facebook"];
        assert_eq!(profile.authenticated_service_ids, vec!["bill"]);
        assert_eq!(
            profile.target_readiness[0].state,
            ProfileReadinessState::NeedsManualSeeding
        );
        assert_eq!(
            profile.target_readiness[1].state,
            ProfileReadinessState::Fresh
        );
        assert_eq!(
            current.profile_seeding_handoffs["last30days-facebook:qbo"].state,
            ProfileSeedingHandoffState::NeedsManualSeeding
        );

        let (same_receipt, replayed) =
            apply_profile_reset(&repository, &plan, "2026-09-10T12:06:00Z", seal_key()).unwrap();
        assert!(replayed);
        assert_eq!(same_receipt, receipt);
    }

    #[test]
    fn runtime_reset_retires_exact_inert_lane_and_preserves_peer() {
        let mut initial = state();
        let target_browser = "session:durable-browser".to_string();
        initial.browsers.insert(
            target_browser.clone(),
            BrowserProcess {
                id: target_browser.clone(),
                profile_id: Some("last30days-facebook".to_string()),
                active_session_ids: vec!["target-session".to_string()],
                ..BrowserProcess::default()
            },
        );
        initial.browsers.insert(
            "peer-browser".to_string(),
            BrowserProcess {
                id: "peer-browser".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                pid: Some(4242),
                active_session_ids: vec!["peer-session".to_string()],
                ..BrowserProcess::default()
            },
        );
        initial.sessions.insert(
            "target-session".to_string(),
            BrowserSession {
                id: "target-session".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                browser_ids: vec![target_browser.clone()],
                tab_ids: vec!["target-tab".to_string()],
                ..BrowserSession::default()
            },
        );
        initial.sessions.insert(
            "peer-session".to_string(),
            BrowserSession {
                id: "peer-session".to_string(),
                profile_id: Some("last30days-facebook".to_string()),
                browser_ids: vec!["peer-browser".to_string()],
                tab_ids: vec!["peer-tab".to_string()],
                ..BrowserSession::default()
            },
        );
        initial.tabs.insert(
            "target-tab".to_string(),
            BrowserTab {
                id: "target-tab".to_string(),
                browser_id: target_browser,
                owner_session_id: Some("target-session".to_string()),
                ..BrowserTab::default()
            },
        );
        initial.tabs.insert(
            "peer-tab".to_string(),
            BrowserTab {
                id: "peer-tab".to_string(),
                browser_id: "peer-browser".to_string(),
                owner_session_id: Some("peer-session".to_string()),
                ..BrowserTab::default()
            },
        );
        let plan = plan_profile_reset(
            &initial,
            &authority(),
            ProfileResetScope::Runtime,
            None,
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "reset-runtime-1",
            seal_key(),
        )
        .unwrap();
        let repository = MemoryRepository::new(initial);

        apply_profile_reset(&repository, &plan, "2026-09-10T12:01:00Z", seal_key()).unwrap();

        let current = repository.load_snapshot().unwrap();
        assert!(!current.browsers.contains_key("session:durable-browser"));
        assert!(!current.sessions.contains_key("target-session"));
        assert!(!current.tabs.contains_key("target-tab"));
        assert!(current.browsers.contains_key("peer-browser"));
        assert!(current.sessions.contains_key("peer-session"));
        assert!(current.tabs.contains_key("peer-tab"));
        assert!(current.profiles.contains_key("last30days-facebook"));
        assert_eq!(
            current.runtime_owner_registry.lifecycle_records()["session:durable-browser"]
                .cleanup_obligation_state,
            CleanupObligationState::Satisfied
        );
    }

    #[test]
    fn unrelated_service_state_revision_does_not_stale_scoped_reset() {
        let initial = state();
        let plan = plan_profile_reset(
            &initial,
            &authority(),
            ProfileResetScope::Runtime,
            None,
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "reset-runtime-stale",
            seal_key(),
        )
        .unwrap();
        let mut changed = initial;
        changed.state_revision += 1;
        let repository = MemoryRepository::new(changed);

        apply_profile_reset(&repository, &plan, "2026-09-10T12:01:00Z", seal_key()).unwrap();

        assert_eq!(
            repository
                .load_snapshot()
                .unwrap()
                .runtime_owner_registry
                .owners()[&plan.profile_identity_digest]
                .state,
            ProfileOwnerState::Orphaned
        );
    }

    #[test]
    fn changed_runtime_owner_revision_refuses_reset_before_effect() {
        let initial = state();
        let plan = plan_profile_reset(
            &initial,
            &authority(),
            ProfileResetScope::Runtime,
            None,
            "2026-09-10T12:00:00Z",
            "2026-09-10T12:05:00Z",
            "reset-runtime-owner-stale",
            seal_key(),
        )
        .unwrap();
        let mut changed = initial;
        crate::runtime_owner_transfer::edit_registry_fixture(
            &mut changed.runtime_owner_registry,
        )
        .registry_revision += 1;
        let repository = MemoryRepository::new(changed);

        let error = apply_profile_reset(&repository, &plan, "2026-09-10T12:01:00Z", seal_key())
            .unwrap_err();

        assert_eq!(error, "profile_reset_plan_stale");
        assert!(repository
            .load_snapshot()
            .unwrap()
            .runtime_owner_registry
            .owner(&plan.profile_identity_digest)
            .is_some_and(|owner| owner.state == ProfileOwnerState::Ready));
    }
}
