//! Durable Service authentication envelope and deterministic decisions.
//!
//! The caller supplies validated Service bindings, current tab identity,
//! challenge admission, and observation times. Persistence, clocks, browser
//! input, credentials, providers, and effect execution remain adapter concerns.

use crate::ServiceTabHandle;
use agent_browser_authentication_control::{
    AuthenticationActionContext, AuthenticationActionFailure, AuthenticationActionKind,
    AuthenticationActionReceipt, AuthenticationRun, AuthenticationRunBinding,
    AuthenticationRunError, AuthenticationRunState, ResponseOnlyAuthenticationAction,
    ResponseOnlySiteLoginAction, SiteLoginActionContext, SiteLoginActionReceipt,
};
use agent_browser_challenge_control::{ChallengeConsumerAdmissionReceipt, ChallengeConsumerKind};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const SERVICE_AUTHENTICATION_RUN_SCHEMA_VERSION: &str =
    "agent-browser.service-authentication-run.v2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServiceAuthenticationRunRecord {
    pub schema_version: String,
    pub request_sha256: String,
    pub idempotency_key_sha256: String,
    pub created_at: String,
    pub deadline_at: String,
    /// Immutable service provenance; absent on unqualified legacy records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_origin: Option<crate::ServiceTimeOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_deadline_ms: Option<u64>,
    pub service_tab_handle: ServiceTabHandle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_consumer_admission: Option<ChallengeConsumerAdmissionReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_effect: Option<PendingAuthenticationEffect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    journey: Option<JourneyMember>,
    /// Missing on older records whose browser activity cannot be disproved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner_activity: Option<OwnerActivity>,
    pub run: AuthenticationRun,
}

/// Stable join order is independent of wall time and survives a restart.
/// Only followers need an extra field. An original run is its own root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JourneyMember {
    root: String,
    position: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum OwnerActivity {
    Unstarted,
    Admitted,
    Retired {
        observation: crate::ServiceTimeOrigin,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthenticationJourneyRole {
    Owner,
    Waiting,
    Verify,
    Reconcile,
    Finished,
}

impl ServiceAuthenticationRunRecord {
    fn journey_root(&self) -> &str {
        self.journey
            .as_ref()
            .map_or(self.request_sha256.as_str(), |j| j.root.as_str())
    }

    fn position(&self) -> u64 {
        self.journey.as_ref().map_or(0, |j| j.position)
    }

    fn finished(&self) -> bool {
        use agent_browser_authentication_control::AuthenticationRunState::*;
        matches!(
            self.run.state,
            Authenticated | Blocked | Failed | Cancelled | OperatorInterventionRequired
        )
    }

    fn compatible(&self, requested: &AuthenticationRunBinding, handle: &ServiceTabHandle) -> bool {
        let same_scope = match (
            &self.service_tab_handle.profile_access,
            &handle.profile_access,
        ) {
            (Some(left), Some(right)) => {
                left.schema_version == right.schema_version
                    && left.parent_policy_revision == right.parent_policy_revision
                    && left.subject_id == right.subject_id
                    && left.identity_assurance == right.identity_assurance
                    && left.connection_state == right.connection_state
                    && left.permissions == right.permissions
            }
            (None, None) => self.run.binding.session_name == requested.session_name,
            _ => false,
        };
        if !same_scope {
            return false;
        }
        // Keep principal, application, tenant, workspace, policy, browser and
        // provider exact. New binding axes are restrictive by default.
        let mut context = requested.clone();
        context
            .session_name
            .clone_from(&self.run.binding.session_name);
        context.agent_id.clone_from(&self.run.binding.agent_id);
        context.task_id.clone_from(&self.run.binding.task_id);
        context
            .login_tab_id
            .clone_from(&self.run.binding.login_tab_id);
        self.run.binding == context
    }
}

fn membership(
    existing: &BTreeMap<String, ServiceAuthenticationRunRecord>,
    binding: &AuthenticationRunBinding,
    handle: &ServiceTabHandle,
) -> Result<Option<JourneyMember>, ServiceAuthenticationRunError> {
    let mut root: Option<&str> = None;
    for record in existing.values() {
        let other = &record.run.binding;
        if other.profile_id != binding.profile_id
            || other.target_service_id != binding.target_service_id
            || (record.finished() && record.pending_effect.is_none())
        {
            continue;
        }
        if !record.compatible(binding, handle) || root.is_some_and(|id| id != record.journey_root())
        {
            return Err(ServiceAuthenticationRunError::JourneyConflict);
        }
        root = Some(record.journey_root());
    }
    let Some(root) = root else { return Ok(None) };
    let position = existing
        .values()
        .filter(|r| r.journey_root() == root)
        .map(ServiceAuthenticationRunRecord::position)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(ServiceAuthenticationRunError::JourneyConflict)?;
    Ok(Some(JourneyMember {
        root: root.to_owned(),
        position,
    }))
}

impl crate::ServiceState {
    /// Resolve the caller's turn without disclosing peer handles or receipt data.
    /// A cancelled owner with an outstanding effect still fences every follower.
    pub fn authentication_journey_role(
        &self,
        record: &ServiceAuthenticationRunRecord,
    ) -> AuthenticationJourneyRole {
        use AuthenticationJourneyRole::*;
        if record.pending_effect.is_some() {
            return Reconcile;
        }
        if record.finished() {
            return Finished;
        }
        let mut role = Owner;
        for peer in self
            .authentication_runs
            .values()
            .filter(|r| r.journey_root() == record.journey_root())
        {
            if !peer.compatible(&record.run.binding, &record.service_tab_handle)
                || peer.pending_effect.is_some()
            {
                return Reconcile;
            }
            if peer.position() >= record.position() {
                continue;
            }
            if !peer.finished() {
                role = Waiting;
            } else if role == Owner
                && (peer.run.state != AuthenticationRunState::Cancelled
                    || !peer.run.action_receipts.is_empty()
                    || !peer.run.site_action_receipts.is_empty())
            {
                role = Verify;
            }
        }
        role
    }

    /// Retire only expired, unstarted predecessors in the caller's exact journey.
    /// The repository commits this decision and the original terminal record together.
    pub fn retire_expired_authentication_predecessors(
        &mut self,
        run_id: &str,
        now: &crate::ServiceTimeOrigin,
    ) -> Result<(), String> {
        let follower = self
            .authentication_runs
            .get(run_id)
            .ok_or("authentication_run_not_found")?;
        follower.require_qualified_deadline(now)?;
        if self.authentication_journey_role(follower) != AuthenticationJourneyRole::Waiting {
            return Ok(());
        }
        let root = follower.journey_root().to_owned();
        let position = follower.position();
        for peer in self
            .authentication_runs
            .values_mut()
            .filter(|peer| peer.journey_root() == root && peer.position() < position)
        {
            if peer.owner_browser_work_unstarted()
                && peer.run.state == AuthenticationRunState::Ready
                && peer.run.transition_count == 0
                && peer.run.used_operation_ids.is_empty()
                && peer.run.action_receipts.is_empty()
                && peer.run.site_action_receipts.is_empty()
                && peer.require_qualified_deadline(now).err().as_deref()
                    == Some("authentication_run_deadline_expired")
            {
                cancel_authentication_run(peer, "service:retire-expired-inactive")
                    .map_err(|error| error.cli_message())?;
                peer.owner_activity = Some(OwnerActivity::Retired {
                    observation: now.clone(),
                });
            }
        }
        Ok(())
    }

    /// Record admission before allowing an owner to address a browser. This and
    /// expiry retirement contend on the same durable state.
    pub fn admit_authentication_owner_browser_work(
        &mut self,
        run_id: &str,
        now: &crate::ServiceTimeOrigin,
    ) -> Result<(), String> {
        let record = self
            .authentication_runs
            .get(run_id)
            .ok_or("authentication_run_not_found")?;
        record.require_qualified_deadline(now)?;
        match self.authentication_journey_role(record) {
            AuthenticationJourneyRole::Owner => (),
            AuthenticationJourneyRole::Reconcile => {
                return Err("authentication_run_effect_outcome_unknown".into())
            }
            _ => return Err("authentication_run_journey_input_held".into()),
        }
        let record = self
            .authentication_runs
            .get_mut(run_id)
            .ok_or("authentication_run_not_found")?;
        record.owner_activity = Some(OwnerActivity::Admitted);
        Ok(())
    }

    /// Clear exactly the entry navigation acknowledged by the browser adapter.
    pub fn complete_authentication_entry_navigation(
        &mut self,
        run_id: &str,
        operation_id: &str,
    ) -> Result<(), String> {
        let record = self
            .authentication_runs
            .get_mut(run_id)
            .ok_or("authentication_run_not_found")?;
        take_matching_pending_effect(
            record,
            operation_id,
            AuthenticationActionKind::NavigateLoginEntry,
        )
        .map_err(|error| error.cli_message())
    }
}

impl ServiceAuthenticationRunRecord {
    pub fn owner_browser_work_unstarted(&self) -> bool {
        matches!(self.owner_activity, Some(OwnerActivity::Unstarted))
    }

    /// Join a current tab to the same profile access scope used at admission.
    pub fn matches_current_access_scope(&self, handle: &ServiceTabHandle) -> bool {
        self.compatible(&self.run.binding, handle)
    }

    /// Recheck the precise navigation reservation before dispatch.
    pub fn require_reserved_entry_navigation(
        &self,
        operation_id: &str,
        now: &crate::ServiceTimeOrigin,
    ) -> Result<(), String> {
        if self.run.state != AuthenticationRunState::Ready
            || !self.pending_effect.as_ref().is_some_and(|pending| {
                pending.operation_id == operation_id
                    && pending.action == AuthenticationActionKind::NavigateLoginEntry
            })
        {
            return Err("authentication_run_entry_navigation_admission_lost".into());
        }
        self.require_qualified_deadline_window(now)
    }

    /// Validate an immutable relative origin against another qualified service
    /// observation. This performs no I/O and does not trust caller/guest UTC.
    pub fn require_qualified_deadline(&self, now: &crate::ServiceTimeOrigin) -> Result<(), String> {
        if self.pending_effect.is_some() {
            return Err("authentication_run_effect_outcome_unknown".into());
        }
        self.require_qualified_deadline_window(now)
    }

    fn require_qualified_deadline_window(
        &self,
        now: &crate::ServiceTimeOrigin,
    ) -> Result<(), String> {
        let origin = self
            .deadline_origin
            .as_ref()
            .ok_or("authentication_run_deadline_origin_unqualified")?;
        let duration = self
            .relative_deadline_ms
            .ok_or("authentication_run_deadline_origin_unqualified")?;
        let deadline = origin.deadline_ms(duration).map_err(str::to_owned)?;
        now.validate().map_err(str::to_owned)?;
        let retained = DateTime::parse_from_rfc3339(&self.deadline_at)
            .map_err(|_| "authentication_run_deadline_evidence_invalid")?
            .timestamp_millis();
        if u64::try_from(retained).ok() != Some(deadline) {
            return Err("authentication_run_deadline_evidence_invalid".into());
        }
        if now.earliest_utc_ms >= deadline {
            return Err("authentication_run_deadline_expired".into());
        }
        if now.latest_utc_ms >= deadline || now.latest_utc_ms < origin.earliest_utc_ms {
            return Err("authentication_run_deadline_time_uncertain".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAuthenticationEffect {
    pub operation_id: String,
    pub action: AuthenticationActionKind,
    pub state_instance_id: String,
    pub reserved_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceAuthenticationRunStartInput {
    pub binding: AuthenticationRunBinding,
    pub idempotency_key: String,
    pub challenge_task_id: Option<String>,
    pub site_policy_id: Option<String>,
    pub deadline_ms: u64,
    pub max_transitions: u32,
    pub current_service_tab_handle: ServiceTabHandle,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedServiceAuthenticationRunStart {
    input: ServiceAuthenticationRunStartInput,
    journey: Option<JourneyMember>,
    pub request_sha256: String,
    pub idempotency_key_sha256: String,
}

impl PreparedServiceAuthenticationRunStart {
    /// Re-read the participants on insertion. A second request can have
    /// committed since the caller prepared its challenge admission.
    pub(crate) fn recheck(
        self,
        existing: &BTreeMap<String, ServiceAuthenticationRunRecord>,
    ) -> Result<ServiceAuthenticationRunStartDecision, ServiceAuthenticationRunError> {
        prepare_service_authentication_run_start(existing, self.input)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceAuthenticationRunStartDecision {
    Replayed(Box<ServiceAuthenticationRunRecord>),
    Create(Box<PreparedServiceAuthenticationRunStart>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAuthenticationRunCompletion {
    Completed,
    TransitionFailed(AuthenticationRunError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceAuthenticationRunError {
    HashFailed(String),
    IdempotencyConflict,
    JourneyConflict,
    JourneyInputHeld,
    ChallengeAdmissionIncomplete,
    CreatedAtInvalid,
    DeadlineInvalid,
    ObservedAtInvalid,
    AuthenticationRunInvalid(AuthenticationRunError),
    DeadlineExpired,
    EffectOutcomeUnknown,
    OperationReplay,
    PendingEffectMissing,
    PendingEffectMismatch,
    CancelFailed(AuthenticationRunError),
}

impl ServiceAuthenticationRunError {
    pub fn cli_message(&self) -> String {
        match self {
            Self::HashFailed(error) => format!("authentication_run_hash_failed:{error}"),
            Self::JourneyConflict => "authentication_run_journey_conflict".to_string(),
            Self::JourneyInputHeld => "authentication_run_journey_input_held".to_string(),
            Self::IdempotencyConflict => "authentication_run_idempotency_conflict".to_string(),
            Self::ChallengeAdmissionIncomplete => {
                "authentication_run_challenge_admission_incomplete".to_string()
            }
            Self::CreatedAtInvalid => "authentication_run_created_at_invalid".to_string(),
            Self::DeadlineInvalid => "authentication_run_deadline_invalid".to_string(),
            Self::ObservedAtInvalid => "authentication_run_observed_at_invalid".to_string(),
            Self::AuthenticationRunInvalid(error) => {
                format!("authentication_run_invalid:{error:?}")
            }
            Self::DeadlineExpired => "authentication_run_deadline_expired".to_string(),
            Self::EffectOutcomeUnknown => "authentication_run_effect_outcome_unknown".to_string(),
            Self::OperationReplay => "authentication_run_operation_replay".to_string(),
            Self::PendingEffectMissing => "authentication_run_pending_effect_missing".to_string(),
            Self::PendingEffectMismatch => "authentication_run_pending_effect_mismatch".to_string(),
            Self::CancelFailed(error) => {
                format!("authentication_run_cancel_failed:{error:?}")
            }
        }
    }
}

/// Aggregate lookup and transition failures retain their original domain so
/// adapters can preserve operation-specific error messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceAuthenticationRunStateError {
    NotFound,
    Envelope(ServiceAuthenticationRunError),
    Transition(AuthenticationRunError),
}

impl ServiceAuthenticationRunStateError {
    pub fn cli_message(&self, transition_error_prefix: &str) -> String {
        match self {
            Self::NotFound => "authentication_run_not_found".to_string(),
            Self::Envelope(error) => error.cli_message(),
            Self::Transition(error) => format!("{transition_error_prefix}:{error:?}"),
        }
    }
}

impl From<ServiceAuthenticationRunError> for ServiceAuthenticationRunStateError {
    fn from(error: ServiceAuthenticationRunError) -> Self {
        Self::Envelope(error)
    }
}

impl From<AuthenticationRunError> for ServiceAuthenticationRunStateError {
    fn from(error: AuthenticationRunError) -> Self {
        Self::Transition(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceAuthenticationRunProjection {
    pub journey_id: String,
    pub schema_version: String,
    pub run_id: String,
    pub state: agent_browser_authentication_control::AuthenticationRunState,
    pub created_at: String,
    pub deadline_at: String,
    pub request_sha256: String,
    pub account_ref_sha256: Option<String>,
    pub organization_ref_sha256: Option<String>,
    pub challenge_provider_id: String,
    pub challenge_provider_tenant_ref_sha256: Option<String>,
    pub challenge_provider_account_ref_sha256: Option<String>,
    pub target_service_id: String,
    pub profile_id: String,
    pub browser_id: String,
    pub session_name: String,
    pub tab_id: String,
    pub transition_count: u32,
    pub action_receipt_count: usize,
    pub observation_receipt_count: usize,
    pub challenge_consumer_admission: Option<ChallengeConsumerAdmissionReceipt>,
    pub effect_pending: bool,
    pub replayed: bool,
}

fn canonical_sha256(value: &impl Serialize) -> Result<String, ServiceAuthenticationRunError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| ServiceAuthenticationRunError::HashFailed(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// Decide replay or new creation before the CLI performs challenge admission.
/// This preserves the existing idempotency and error ordering without moving
/// challenge authority into the model.
pub fn prepare_service_authentication_run_start(
    existing: &BTreeMap<String, ServiceAuthenticationRunRecord>,
    input: ServiceAuthenticationRunStartInput,
) -> Result<ServiceAuthenticationRunStartDecision, ServiceAuthenticationRunError> {
    let idempotency_key_sha256 = canonical_sha256(&input.idempotency_key)?;
    let request_sha256 = canonical_sha256(&(
        &input.binding,
        &idempotency_key_sha256,
        &input.challenge_task_id,
        &input.site_policy_id,
        input.deadline_ms,
        input.max_transitions,
    ))?;
    if let Some(existing) = existing
        .values()
        .find(|record| record.idempotency_key_sha256 == idempotency_key_sha256)
    {
        if existing.request_sha256 != request_sha256 {
            return Err(ServiceAuthenticationRunError::IdempotencyConflict);
        }
        return Ok(ServiceAuthenticationRunStartDecision::Replayed(Box::new(
            existing.clone(),
        )));
    }
    Ok(ServiceAuthenticationRunStartDecision::Create(Box::new(
        PreparedServiceAuthenticationRunStart {
            journey: membership(existing, &input.binding, &input.current_service_tab_handle)?,
            input,
            request_sha256,
            idempotency_key_sha256,
        },
    )))
}

pub fn complete_service_authentication_run_start(
    prepared: PreparedServiceAuthenticationRunStart,
    challenge_consumer_admission: Option<ChallengeConsumerAdmissionReceipt>,
) -> Result<ServiceAuthenticationRunRecord, ServiceAuthenticationRunError> {
    let challenge_binding_complete = match (
        prepared.input.challenge_task_id.as_deref(),
        prepared.input.site_policy_id.as_deref(),
        challenge_consumer_admission.as_ref(),
    ) {
        (None, None, None) => true,
        (Some(task_id), Some(_), Some(admission)) => {
            admission.challenge_task_id == task_id
                && admission.consumer == ChallengeConsumerKind::Authentication
                && admission.consumer_operation_id == prepared.idempotency_key_sha256
        }
        _ => false,
    };
    if !challenge_binding_complete {
        return Err(ServiceAuthenticationRunError::ChallengeAdmissionIncomplete);
    }

    let created = DateTime::parse_from_rfc3339(&prepared.input.created_at)
        .map_err(|_| ServiceAuthenticationRunError::CreatedAtInvalid)?
        .with_timezone(&Utc);
    let deadline_delta = i64::try_from(prepared.input.deadline_ms)
        .map_err(|_| ServiceAuthenticationRunError::DeadlineInvalid)?;
    let deadline_at = (created + Duration::milliseconds(deadline_delta)).to_rfc3339();
    let run_id = format!("authrun-{}", &prepared.request_sha256[..24]);
    let run = AuthenticationRun::new(
        run_id,
        prepared.input.binding,
        prepared.input.max_transitions,
    )
    .map_err(ServiceAuthenticationRunError::AuthenticationRunInvalid)?;
    Ok(ServiceAuthenticationRunRecord {
        schema_version: SERVICE_AUTHENTICATION_RUN_SCHEMA_VERSION.to_string(),
        request_sha256: prepared.request_sha256,
        idempotency_key_sha256: prepared.idempotency_key_sha256,
        created_at: created.to_rfc3339(),
        deadline_at,
        deadline_origin: None,
        relative_deadline_ms: None,
        service_tab_handle: prepared.input.current_service_tab_handle,
        challenge_consumer_admission,
        pending_effect: None,
        journey: prepared.journey,
        owner_activity: Some(OwnerActivity::Unstarted),
        run,
    })
}

pub fn project_service_authentication_run(
    record: &ServiceAuthenticationRunRecord,
    replayed: bool,
) -> ServiceAuthenticationRunProjection {
    ServiceAuthenticationRunProjection {
        schema_version: record.schema_version.clone(),
        journey_id: format!("journey-{}", record.journey_root()),
        run_id: record.run.run_id.clone(),
        state: record.run.state,
        created_at: record.created_at.clone(),
        deadline_at: record.deadline_at.clone(),
        request_sha256: record.request_sha256.clone(),
        account_ref_sha256: canonical_sha256(&record.run.binding.target_account_ref).ok(),
        organization_ref_sha256: canonical_sha256(&record.run.binding.target_organization_ref).ok(),
        challenge_provider_id: record.run.binding.challenge_provider_id.clone(),
        challenge_provider_tenant_ref_sha256: canonical_sha256(
            &record.run.binding.challenge_provider_tenant_ref,
        )
        .ok(),
        challenge_provider_account_ref_sha256: canonical_sha256(
            &record.run.binding.challenge_provider_account_ref,
        )
        .ok(),
        target_service_id: record.run.binding.target_service_id.clone(),
        profile_id: record.run.binding.profile_id.clone(),
        browser_id: record.run.binding.browser_id.clone(),
        session_name: record.run.binding.session_name.clone(),
        tab_id: record.run.binding.login_tab_id.clone(),
        transition_count: record.run.transition_count,
        action_receipt_count: record.run.action_receipts.len()
            + record.run.site_action_receipts.len(),
        observation_receipt_count: record.run.site_observation_receipts.len(),
        challenge_consumer_admission: record.challenge_consumer_admission.clone(),
        effect_pending: record.pending_effect.is_some(),
        replayed,
    }
}

pub fn require_live_authentication_run(
    record: &ServiceAuthenticationRunRecord,
    observed_at: &str,
) -> Result<(), ServiceAuthenticationRunError> {
    let deadline = DateTime::parse_from_rfc3339(&record.deadline_at)
        .map_err(|_| ServiceAuthenticationRunError::DeadlineInvalid)?
        .with_timezone(&Utc);
    let observed = DateTime::parse_from_rfc3339(observed_at)
        .map_err(|_| ServiceAuthenticationRunError::ObservedAtInvalid)?
        .with_timezone(&Utc);
    if observed > deadline {
        return Err(ServiceAuthenticationRunError::DeadlineExpired);
    }
    if record.pending_effect.is_some() {
        return Err(ServiceAuthenticationRunError::EffectOutcomeUnknown);
    }
    Ok(())
}

pub fn reserve_authentication_effect(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
    action: AuthenticationActionKind,
    state_instance_id: &str,
    reserved_at: &str,
    observed_at: &str,
) -> Result<(), ServiceAuthenticationRunError> {
    require_live_authentication_run(record, observed_at)?;
    if record.run.used_operation_ids.contains(operation_id) {
        return Err(ServiceAuthenticationRunError::OperationReplay);
    }
    record.pending_effect = Some(PendingAuthenticationEffect {
        operation_id: operation_id.to_string(),
        action,
        state_instance_id: state_instance_id.to_string(),
        reserved_at: reserved_at.to_string(),
    });
    record.owner_activity = Some(OwnerActivity::Admitted);
    Ok(())
}

fn take_matching_pending_effect(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
    expected_action: AuthenticationActionKind,
) -> Result<(), ServiceAuthenticationRunError> {
    let pending = record
        .pending_effect
        .as_ref()
        .ok_or(ServiceAuthenticationRunError::PendingEffectMissing)?;
    if pending.operation_id != operation_id || pending.action != expected_action {
        return Err(ServiceAuthenticationRunError::PendingEffectMismatch);
    }
    record.pending_effect = None;
    Ok(())
}

#[derive(Clone)]
struct OneShotSiteAction(Result<SiteLoginActionReceipt, AuthenticationActionFailure>);

impl ResponseOnlySiteLoginAction for OneShotSiteAction {
    fn execute(
        &mut self,
        _context: &SiteLoginActionContext<'_>,
    ) -> Result<SiteLoginActionReceipt, AuthenticationActionFailure> {
        self.0.clone()
    }
}

#[derive(Clone)]
struct OneShotAuthenticationAction(
    Result<AuthenticationActionReceipt, AuthenticationActionFailure>,
);

impl ResponseOnlyAuthenticationAction for OneShotAuthenticationAction {
    fn execute(
        &mut self,
        _context: &AuthenticationActionContext<'_>,
    ) -> Result<AuthenticationActionReceipt, AuthenticationActionFailure> {
        self.0.clone()
    }
}

pub fn complete_site_authentication_action(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
    expected_action: AuthenticationActionKind,
    outcome: Result<SiteLoginActionReceipt, AuthenticationActionFailure>,
) -> Result<ServiceAuthenticationRunCompletion, ServiceAuthenticationRunError> {
    take_matching_pending_effect(record, operation_id, expected_action)?;
    let mut adapter = OneShotSiteAction(outcome);
    Ok(
        match record
            .run
            .submit_account_identifier(operation_id, &mut adapter)
        {
            Ok(_) => ServiceAuthenticationRunCompletion::Completed,
            Err(error) => ServiceAuthenticationRunCompletion::TransitionFailed(error),
        },
    )
}

pub fn complete_credential_delivery_action(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
    challenge_id: &str,
    outcome: Result<AuthenticationActionReceipt, AuthenticationActionFailure>,
) -> Result<ServiceAuthenticationRunCompletion, ServiceAuthenticationRunError> {
    take_matching_pending_effect(
        record,
        operation_id,
        AuthenticationActionKind::SubmitNativeStoredCredentials,
    )?;
    let mut adapter = OneShotAuthenticationAction(outcome);
    Ok(
        match record.run.submit_credentials_and_trigger_delivery(
            operation_id,
            challenge_id,
            &mut adapter,
        ) {
            Ok(_) => ServiceAuthenticationRunCompletion::Completed,
            Err(error) => ServiceAuthenticationRunCompletion::TransitionFailed(error),
        },
    )
}

pub fn complete_challenge_authentication_action(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
    challenge_id: &str,
    outcome: Result<AuthenticationActionReceipt, AuthenticationActionFailure>,
) -> Result<ServiceAuthenticationRunCompletion, ServiceAuthenticationRunError> {
    take_matching_pending_effect(record, operation_id, AuthenticationActionKind::SubmitSmsOtp)?;
    let mut adapter = OneShotAuthenticationAction(outcome);
    Ok(
        match record
            .run
            .consume_challenge(operation_id, challenge_id, 1, &mut adapter)
        {
            Ok(_) => ServiceAuthenticationRunCompletion::Completed,
            Err(error) => ServiceAuthenticationRunCompletion::TransitionFailed(error),
        },
    )
}

pub fn cancel_authentication_run(
    record: &mut ServiceAuthenticationRunRecord,
    operation_id: &str,
) -> Result<(), ServiceAuthenticationRunError> {
    record
        .run
        .cancel(operation_id)
        .map_err(ServiceAuthenticationRunError::CancelFailed)
}

pub fn authentication_run_map_is_empty(
    value: &BTreeMap<String, ServiceAuthenticationRunRecord>,
) -> bool {
    value.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServiceState;
    use agent_browser_authentication_control::{
        AuthenticationChallengeChannel, AuthenticationRunState, AuthenticationVerificationContext,
        AuthenticationVerifier, AuthenticationVerifierFailure, AuthenticationVerifierReceipt,
        ProviderWatchReceipt, SiteLoginObservationReceipt, SiteLoginState,
    };
    use agent_browser_challenge_control::{
        ChallengeConsumerAdmission, ChallengeTaskAdmission, ChallengeTaskCooldown,
        ChallengeTaskOutcome,
    };

    fn binding() -> AuthenticationRunBinding {
        AuthenticationRunBinding {
            service_id: "service-1".to_string(),
            agent_id: "agent-1".to_string(),
            task_id: "task-1".to_string(),
            principal_id: "principal-1".to_string(),
            target_service_id: "target-1".to_string(),
            target_account_ref: "opaque-account-canary".to_string(),
            target_organization_ref: "opaque-organization-canary".to_string(),
            challenge_provider_id: "provider-1".to_string(),
            challenge_provider_tenant_ref: "opaque-tenant-canary".to_string(),
            challenge_provider_account_ref: "opaque-provider-account-canary".to_string(),
            profile_id: "profile-1".to_string(),
            browser_id: "browser-1".to_string(),
            session_name: "session-1".to_string(),
            login_tab_id: "tab-1".to_string(),
            site_recipe_id: "recipe-1".to_string(),
            policy_digest: "a".repeat(64),
        }
    }

    fn start_input(idempotency_key: &str) -> ServiceAuthenticationRunStartInput {
        ServiceAuthenticationRunStartInput {
            binding: binding(),
            idempotency_key: idempotency_key.to_string(),
            challenge_task_id: None,
            site_policy_id: None,
            deadline_ms: 120_000,
            max_transitions: 16,
            current_service_tab_handle: ServiceTabHandle {
                browser_id: "browser-1".to_string(),
                tab_id: "tab-1".to_string(),
                valid: true,
                ..ServiceTabHandle::default()
            },
            created_at: "2026-09-17T12:00:00Z".to_string(),
        }
    }

    fn create_record(idempotency_key: &str) -> ServiceAuthenticationRunRecord {
        let decision = prepare_service_authentication_run_start(
            &BTreeMap::new(),
            start_input(idempotency_key),
        )
        .unwrap();
        let ServiceAuthenticationRunStartDecision::Create(prepared) = decision else {
            panic!("new input unexpectedly replayed");
        };
        complete_service_authentication_run_start(*prepared, None).unwrap()
    }

    #[test]
    fn start_round_trips_and_projection_redacts_opaque_inputs() {
        let record = create_record("raw-idempotency-canary");
        let encoded = serde_json::to_value(&record).unwrap();
        let decoded: ServiceAuthenticationRunRecord = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, record);
        let projection =
            serde_json::to_string(&project_service_authentication_run(&record, false)).unwrap();
        for secret in [
            "raw-idempotency-canary",
            "opaque-account-canary",
            "opaque-organization-canary",
            "opaque-tenant-canary",
            "opaque-provider-account-canary",
        ] {
            assert!(!projection.contains(secret));
        }
        assert!(authentication_run_map_is_empty(&BTreeMap::new()));
    }

    #[test]
    fn start_replays_exact_request_and_rejects_changed_request() {
        let record = create_record("stable-key");
        let records = BTreeMap::from([(record.run.run_id.clone(), record.clone())]);
        assert_eq!(
            prepare_service_authentication_run_start(&records, start_input("stable-key")).unwrap(),
            ServiceAuthenticationRunStartDecision::Replayed(Box::new(record))
        );
        let mut changed = start_input("stable-key");
        changed.deadline_ms += 1;
        assert_eq!(
            prepare_service_authentication_run_start(&records, changed).unwrap_err(),
            ServiceAuthenticationRunError::IdempotencyConflict
        );
    }

    #[test]
    fn typed_challenge_admission_is_required_and_bound_to_the_prepared_start() {
        let mut input = start_input("challenge-key");
        input.challenge_task_id = Some("challenge-1".to_string());
        input.site_policy_id = Some("site-policy-1".to_string());
        let decision = prepare_service_authentication_run_start(&BTreeMap::new(), input).unwrap();
        let ServiceAuthenticationRunStartDecision::Create(prepared) = decision else {
            panic!("new input unexpectedly replayed");
        };
        assert_eq!(
            complete_service_authentication_run_start(*prepared.clone(), None).unwrap_err(),
            ServiceAuthenticationRunError::ChallengeAdmissionIncomplete
        );
        let admission = ChallengeConsumerAdmissionReceipt {
            schema_version: "agent-browser.challenge-consumer-admission.v1".to_string(),
            challenge_task_id: "challenge-1".to_string(),
            consumer: ChallengeConsumerKind::Authentication,
            consumer_operation_id: prepared.idempotency_key_sha256.clone(),
            site_policy_digest: "b".repeat(64),
            downstream_intent_id: "authentication-run-start".to_string(),
            challenge_outcome: ChallengeTaskOutcome::Passed,
            challenge_admission: ChallengeTaskAdmission::Admitted,
            challenge_cooldown: ChallengeTaskCooldown::NotRequired,
            challenge_emitted_effects: false,
            consumer_admission: ChallengeConsumerAdmission::Admitted,
        };
        let record =
            complete_service_authentication_run_start(*prepared, Some(admission.clone())).unwrap();
        assert_eq!(record.challenge_consumer_admission, Some(admission));
    }

    #[test]
    fn liveness_reservation_replay_and_pending_fences_are_deterministic() {
        let mut record = create_record("reservation-key");
        require_live_authentication_run(&record, "2026-09-17T12:01:00Z").unwrap();
        assert_eq!(
            require_live_authentication_run(&record, "2026-09-17T12:03:00Z").unwrap_err(),
            ServiceAuthenticationRunError::DeadlineExpired
        );
        reserve_authentication_effect(
            &mut record,
            "operation-1",
            AuthenticationActionKind::SubmitAccountIdentifier,
            "state-1",
            "2026-09-17T12:01:00Z",
            "2026-09-17T12:01:01Z",
        )
        .unwrap();
        assert!(project_service_authentication_run(&record, false).effect_pending);
        assert_eq!(
            reserve_authentication_effect(
                &mut record,
                "operation-2",
                AuthenticationActionKind::SubmitAccountIdentifier,
                "state-1",
                "2026-09-17T12:01:02Z",
                "2026-09-17T12:01:03Z",
            )
            .unwrap_err(),
            ServiceAuthenticationRunError::EffectOutcomeUnknown
        );
    }

    fn identifier_ready_record(idempotency_key: &str) -> ServiceAuthenticationRunRecord {
        let mut record = create_record(idempotency_key);
        record
            .run
            .observe_site_login_state(
                "observe-1",
                SiteLoginObservationReceipt {
                    observer_id: "observer-1".to_string(),
                    target_service_id: "target-1".to_string(),
                    target_account_ref: "opaque-account-canary".to_string(),
                    profile_id: "profile-1".to_string(),
                    browser_id: "browser-1".to_string(),
                    session_name: "session-1".to_string(),
                    tab_id: "tab-1".to_string(),
                    origin_verified: true,
                    page_state_fresh: true,
                    site_state: SiteLoginState::IdentifierForm,
                    state_instance_id: "state-1".to_string(),
                    exact_account_authenticated: false,
                    browser_chrome_semantics_used: false,
                },
            )
            .unwrap();
        record
    }

    fn identifier_receipt() -> SiteLoginActionReceipt {
        SiteLoginActionReceipt {
            provider_id: "provider-1".to_string(),
            effect_id: "effect-1".to_string(),
            action: AuthenticationActionKind::SubmitAccountIdentifier,
            state_instance_id: "state-1".to_string(),
            response_only_material_consumption: true,
            secret_material_exposed: false,
            browser_chrome_semantics_used: false,
            persistence_verified: false,
        }
    }

    #[test]
    fn completion_consumes_pending_fence_and_preserves_success_or_failure_state() {
        for (suffix, outcome, expected_state, expected_completion) in [
            (
                "success",
                Ok(identifier_receipt()),
                AuthenticationRunState::Ready,
                ServiceAuthenticationRunCompletion::Completed,
            ),
            (
                "failure",
                Err(AuthenticationActionFailure::EffectUnproven),
                AuthenticationRunState::Blocked,
                ServiceAuthenticationRunCompletion::TransitionFailed(
                    AuthenticationRunError::ActionFailed,
                ),
            ),
        ] {
            let mut record = identifier_ready_record(suffix);
            reserve_authentication_effect(
                &mut record,
                "submit-1",
                AuthenticationActionKind::SubmitAccountIdentifier,
                "state-1",
                "2026-09-17T12:01:00Z",
                "2026-09-17T12:01:01Z",
            )
            .unwrap();
            let completion = complete_site_authentication_action(
                &mut record,
                "submit-1",
                AuthenticationActionKind::SubmitAccountIdentifier,
                outcome,
            )
            .unwrap();
            assert_eq!(completion, expected_completion);
            assert_eq!(record.run.state, expected_state);
            assert!(!project_service_authentication_run(&record, false).effect_pending);
        }
    }

    #[test]
    fn cancellation_uses_the_canonical_authentication_transition() {
        let mut record = create_record("cancel-key");
        cancel_authentication_run(&mut record, "cancel-1").unwrap();
        assert_eq!(record.run.state, AuthenticationRunState::Cancelled);
        assert_eq!(
            cancel_authentication_run(&mut record, "cancel-2").unwrap_err(),
            ServiceAuthenticationRunError::CancelFailed(AuthenticationRunError::UnexpectedState)
        );
    }

    fn participant(state: &mut ServiceState, seat: &str) -> ServiceAuthenticationRunRecord {
        let mut input = start_input(seat);
        input.binding.agent_id = seat.to_owned();
        input.binding.task_id = format!("task-{seat}");
        input.binding.login_tab_id = format!("tab-{seat}");
        input.current_service_tab_handle.tab_id = input.binding.login_tab_id.clone();
        let ServiceAuthenticationRunStartDecision::Create(prepared) = state
            .prepare_service_authentication_run_start(input)
            .unwrap()
        else {
            panic!("each participant needs its own access check");
        };
        state
            .complete_service_authentication_run_start(*prepared, None)
            .unwrap()
    }

    #[test]
    fn journey_keeps_one_input_owner_after_peer_cancellation_and_restart() {
        let mut state = ServiceState::default();
        let first = participant(&mut state, "first").run.run_id;
        let second = participant(&mut state, "second").run.run_id;
        let third = participant(&mut state, "third").run.run_id;
        let reserve = |state: &mut ServiceState, id: &str| {
            state.reserve_service_authentication_effect(
                id,
                "submit",
                AuthenticationActionKind::SubmitAccountIdentifier,
                "page",
                "2026-09-17T12:01:00Z",
                "2026-09-17T12:01:00Z",
            )
        };
        assert!(reserve(&mut state, &second).is_err());
        state
            .cancel_service_authentication_run(&second, "detach")
            .unwrap();
        let mut restored: ServiceState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        reserve(&mut restored, &first).unwrap();
        restored
            .cancel_service_authentication_run(&first, "lost")
            .unwrap();
        assert!(reserve(&mut restored, &third).is_err());
        assert_eq!(
            restored
                .service_authentication_run(&third)
                .unwrap()
                .run
                .state,
            AuthenticationRunState::Ready
        );
    }

    #[test]
    fn journey_rechecks_concurrent_preparations_at_insertion() {
        let mut state = ServiceState::default();
        let ServiceAuthenticationRunStartDecision::Create(second) = state
            .prepare_service_authentication_run_start(start_input("second"))
            .unwrap()
        else {
            panic!("unexpected replay")
        };
        let first = participant(&mut state, "first");
        let second = state
            .complete_service_authentication_run_start(*second, None)
            .unwrap();
        assert_ne!(first.run.run_id, second.run.run_id);
        assert_eq!(
            project_service_authentication_run(&first, false).journey_id,
            project_service_authentication_run(&second, false).journey_id
        );
        assert_eq!(
            state.authentication_journey_role(&second),
            AuthenticationJourneyRole::Waiting
        );
        state
            .cancel_service_authentication_run(&first.run.run_id, "release")
            .unwrap();
        assert_eq!(
            state.authentication_journey_role(&second),
            AuthenticationJourneyRole::Owner
        );
    }

    #[test]
    fn journey_keeps_conflicting_workspaces_out_and_requires_separate_verification() {
        let mut state = ServiceState::default();
        let first = participant(&mut state, "first");
        let second = participant(&mut state, "second");
        let mut other = start_input("other");
        other.binding.target_organization_ref = "another-workspace".to_string();
        let before = state.clone();
        assert_eq!(
            state.prepare_service_authentication_run_start(other),
            Err(ServiceAuthenticationRunError::JourneyConflict)
        );
        assert_eq!(state, before);
        state
            .authentication_runs
            .get_mut(&first.run.run_id)
            .unwrap()
            .run
            .state = AuthenticationRunState::Authenticated;
        assert_eq!(
            state.authentication_journey_role(&second),
            AuthenticationJourneyRole::Verify
        );
        assert_eq!(
            state
                .service_authentication_run(&second.run.run_id)
                .unwrap()
                .run
                .state,
            AuthenticationRunState::Ready
        );
    }

    #[test]
    fn journey_allows_distinct_task_sessions_but_rejects_a_different_access_scope() {
        let mut state = ServiceState::default();
        let mut one = start_input("one");
        one.current_service_tab_handle.profile_access = Some(crate::ProfileChildAccess::default());
        let mut two = one.clone();
        two.idempotency_key = "two".into();
        two.binding.session_name = "peer-session".into();
        two.binding.login_tab_id = "peer-tab".into();
        two.binding.task_id = "peer-task".into();
        two.current_service_tab_handle.session_name = Some("peer-session".into());
        two.current_service_tab_handle.tab_id = "peer-tab".into();
        let ServiceAuthenticationRunStartDecision::Create(prepared) =
            state.prepare_service_authentication_run_start(one).unwrap()
        else {
            panic!("new start")
        };
        let first = state
            .complete_service_authentication_run_start(*prepared, None)
            .unwrap();
        let mut conflict = two.clone();
        conflict
            .current_service_tab_handle
            .profile_access
            .as_mut()
            .unwrap()
            .parent_policy_revision += 1;
        assert_eq!(
            state.prepare_service_authentication_run_start(conflict),
            Err(ServiceAuthenticationRunError::JourneyConflict)
        );
        let ServiceAuthenticationRunStartDecision::Create(prepared) =
            state.prepare_service_authentication_run_start(two).unwrap()
        else {
            panic!("independent participant")
        };
        let second = state
            .complete_service_authentication_run_start(*prepared, None)
            .unwrap();
        assert_eq!(first.journey_root(), second.journey_root());
        assert_eq!(
            state.authentication_journey_role(&second),
            AuthenticationJourneyRole::Waiting
        );
    }

    fn aggregate_with_record(record: ServiceAuthenticationRunRecord) -> (ServiceState, String) {
        let run_id = record.run.run_id.clone();
        let state = ServiceState {
            authentication_runs: BTreeMap::from([(run_id.clone(), record)]),
            ..ServiceState::default()
        };
        (state, run_id)
    }

    fn watch_receipt() -> ProviderWatchReceipt {
        ProviderWatchReceipt {
            provider_id: "provider-1".to_string(),
            watch_id: "watch-1".to_string(),
            delivery_fence_id: "fence-1".to_string(),
            ready_before_delivery: true,
        }
    }

    #[test]
    fn aggregate_start_inserts_only_completed_records_and_replays_without_mutation() {
        let mut state = ServiceState::default();
        let mut input = start_input("aggregate-start");
        input.challenge_task_id = Some("challenge-1".to_string());
        let ServiceAuthenticationRunStartDecision::Create(prepared) = state
            .prepare_service_authentication_run_start(input)
            .unwrap()
        else {
            panic!("new input unexpectedly replayed");
        };
        assert_eq!(
            state.complete_service_authentication_run_start(*prepared, None),
            Err(ServiceAuthenticationRunError::ChallengeAdmissionIncomplete)
        );
        assert_eq!(state, ServiceState::default());

        let input = start_input("aggregate-start");
        let ServiceAuthenticationRunStartDecision::Create(prepared) = state
            .prepare_service_authentication_run_start(input.clone())
            .unwrap()
        else {
            panic!("failed completion must not insert a replay record");
        };
        let record = state
            .complete_service_authentication_run_start(*prepared, None)
            .unwrap();
        assert_eq!(
            state.service_authentication_run(&record.run.run_id),
            Some(&record)
        );
        let before = state.clone();
        assert_eq!(
            state
                .prepare_service_authentication_run_start(input.clone())
                .unwrap(),
            ServiceAuthenticationRunStartDecision::Replayed(Box::new(record))
        );
        let mut changed = input;
        changed.deadline_ms += 1;
        assert_eq!(
            state.prepare_service_authentication_run_start(changed),
            Err(ServiceAuthenticationRunError::IdempotencyConflict)
        );
        assert_eq!(state, before);
    }

    #[test]
    fn aggregate_lookup_errors_preserve_adapter_error_domains() {
        let mut state = ServiceState::default();
        assert!(state.service_authentication_run("missing").is_none());
        let error = state
            .cancel_service_authentication_run("missing", "cancel")
            .unwrap_err();
        assert_eq!(error, ServiceAuthenticationRunStateError::NotFound);
        assert_eq!(error.cli_message("unused"), "authentication_run_not_found");
        assert_eq!(
            ServiceAuthenticationRunStateError::from(
                ServiceAuthenticationRunError::DeadlineExpired
            )
            .cli_message("unused"),
            "authentication_run_deadline_expired"
        );
        assert_eq!(
            ServiceAuthenticationRunStateError::from(AuthenticationRunError::UnexpectedState)
                .cli_message("authentication_run_observe_failed"),
            "authentication_run_observe_failed:UnexpectedState"
        );
        assert_eq!(state, ServiceState::default());
    }

    #[test]
    fn aggregate_observe_and_watch_check_liveness_before_transition_validation() {
        let record = create_record("aggregate-live");
        let receipt = identifier_ready_record("observation")
            .run
            .site_observation_receipts[0]
            .clone();
        let (mut state, run_id) = aggregate_with_record(record);
        for (observed_at, expected) in [
            ("invalid", ServiceAuthenticationRunError::ObservedAtInvalid),
            (
                "2026-09-17T12:03:00Z",
                ServiceAuthenticationRunError::DeadlineExpired,
            ),
        ] {
            let before = state.clone();
            assert_eq!(
                state.observe_service_authentication_run(&run_id, "", receipt.clone(), observed_at),
                Err(ServiceAuthenticationRunStateError::Envelope(
                    expected.clone()
                ))
            );
            assert_eq!(
                state.prepare_service_authentication_watch(
                    &run_id,
                    "",
                    "",
                    AuthenticationChallengeChannel::SmsOtp,
                    watch_receipt(),
                    observed_at
                ),
                Err(ServiceAuthenticationRunStateError::Envelope(expected))
            );
            assert_eq!(state, before);
        }
        let observed_at = "2026-09-17T12:01:00Z";
        assert_eq!(
            state.observe_service_authentication_run(&run_id, "", receipt.clone(), observed_at),
            Err(ServiceAuthenticationRunStateError::Transition(
                AuthenticationRunError::OperationIdMissing
            ))
        );
        assert_eq!(
            state.prepare_service_authentication_watch(
                &run_id,
                "",
                "",
                AuthenticationChallengeChannel::SmsOtp,
                watch_receipt(),
                observed_at
            ),
            Err(ServiceAuthenticationRunStateError::Transition(
                AuthenticationRunError::OperationIdMissing
            ))
        );
        let updated = state
            .observe_service_authentication_run(&run_id, "observe", receipt.clone(), observed_at)
            .unwrap();
        assert_eq!(
            updated.run.state,
            AuthenticationRunState::AwaitingIdentifier
        );
        state
            .reserve_service_authentication_effect(
                &run_id,
                "effect",
                AuthenticationActionKind::SubmitAccountIdentifier,
                "state-1",
                observed_at,
                observed_at,
            )
            .unwrap();
        let before = state.clone();
        assert_eq!(
            state.observe_service_authentication_run(&run_id, "", receipt, observed_at),
            Err(ServiceAuthenticationRunStateError::Envelope(
                ServiceAuthenticationRunError::EffectOutcomeUnknown
            ))
        );
        assert_eq!(
            state.prepare_service_authentication_watch(
                &run_id,
                "",
                "",
                AuthenticationChallengeChannel::SmsOtp,
                watch_receipt(),
                observed_at
            ),
            Err(ServiceAuthenticationRunStateError::Envelope(
                ServiceAuthenticationRunError::EffectOutcomeUnknown
            ))
        );
        assert_eq!(state, before);
    }

    #[test]
    fn aggregate_site_completion_retains_pending_fences_and_failed_transition_state() {
        for outcome in [
            Ok(identifier_receipt()),
            Err(AuthenticationActionFailure::EffectUnproven),
        ] {
            let (mut state, run_id) =
                aggregate_with_record(identifier_ready_record("aggregate-site"));
            let reserved = state
                .reserve_service_authentication_effect(
                    &run_id,
                    "submit",
                    AuthenticationActionKind::SubmitAccountIdentifier,
                    "state-1",
                    "2026-09-17T12:01:00Z",
                    "2026-09-17T12:01:00Z",
                )
                .unwrap();
            assert!(reserved.pending_effect.is_some());
            let before = state.clone();
            assert_eq!(
                state.complete_service_authentication_site_action(
                    &run_id,
                    "different",
                    AuthenticationActionKind::SubmitAccountIdentifier,
                    outcome.clone()
                ),
                Err(ServiceAuthenticationRunStateError::Envelope(
                    ServiceAuthenticationRunError::PendingEffectMismatch
                ))
            );
            assert_eq!(state, before);
            let (updated, completion) = state
                .complete_service_authentication_site_action(
                    &run_id,
                    "submit",
                    AuthenticationActionKind::SubmitAccountIdentifier,
                    outcome.clone(),
                )
                .unwrap();
            assert_eq!(state.service_authentication_run(&run_id), Some(&updated));
            assert!(updated.pending_effect.is_none());
            assert!(updated.run.used_operation_ids.contains("submit"));
            if outcome.is_ok() {
                assert_eq!(completion, ServiceAuthenticationRunCompletion::Completed);
                assert_eq!(updated.run.state, AuthenticationRunState::Ready);
            } else {
                assert_eq!(
                    completion,
                    ServiceAuthenticationRunCompletion::TransitionFailed(
                        AuthenticationRunError::ActionFailed
                    )
                );
                assert_eq!(updated.run.state, AuthenticationRunState::Blocked);
            }
        }
    }

    #[test]
    fn aggregate_delivery_and_challenge_completion_preserve_failed_action_mutations() {
        for challenge_action in [false, true] {
            let (mut state, run_id) = aggregate_with_record(create_record("aggregate-challenge"));
            let observed_at = "2026-09-17T12:01:00Z";
            let prepared = state
                .prepare_service_authentication_watch(
                    &run_id,
                    "watch",
                    "challenge-1",
                    AuthenticationChallengeChannel::SmsOtp,
                    watch_receipt(),
                    observed_at,
                )
                .unwrap();
            assert_eq!(state.service_authentication_run(&run_id), Some(&prepared));
            assert_eq!(
                prepared.run.state,
                AuthenticationRunState::ObservingDelivery
            );
            let action = if challenge_action {
                state
                    .authentication_runs
                    .get_mut(&run_id)
                    .unwrap()
                    .run
                    .mark_delivery_triggered("trigger", "challenge-1")
                    .unwrap();
                AuthenticationActionKind::SubmitSmsOtp
            } else {
                AuthenticationActionKind::SubmitNativeStoredCredentials
            };
            state
                .reserve_service_authentication_effect(
                    &run_id,
                    "effect",
                    action,
                    "state-1",
                    observed_at,
                    observed_at,
                )
                .unwrap();
            let failure = Err(AuthenticationActionFailure::EffectUnproven);
            let (updated, completion) = if challenge_action {
                state
                    .complete_service_authentication_challenge_action(
                        &run_id,
                        "effect",
                        "challenge-1",
                        failure,
                    )
                    .unwrap()
            } else {
                state
                    .complete_service_authentication_delivery_action(
                        &run_id,
                        "effect",
                        "challenge-1",
                        failure,
                    )
                    .unwrap()
            };
            assert_eq!(
                completion,
                ServiceAuthenticationRunCompletion::TransitionFailed(
                    AuthenticationRunError::ActionFailed
                )
            );
            assert_eq!(updated.run.state, AuthenticationRunState::Blocked);
            assert!(updated.run.used_operation_ids.contains("effect"));
            assert!(updated.pending_effect.is_none());
            assert_eq!(state.service_authentication_run(&run_id), Some(&updated));
        }
    }

    struct TestVerifier(Result<AuthenticationVerifierReceipt, AuthenticationVerifierFailure>);

    impl AuthenticationVerifier for TestVerifier {
        fn verify(
            &mut self,
            _context: &AuthenticationVerificationContext<'_>,
        ) -> Result<AuthenticationVerifierReceipt, AuthenticationVerifierFailure> {
            self.0.clone()
        }
    }

    #[test]
    fn aggregate_verify_returns_post_transition_record_with_optional_error() {
        let receipt = AuthenticationVerifierReceipt {
            verifier_id: "verifier-1".to_string(),
            target_service_id: "target-1".to_string(),
            target_account_ref: "opaque-account-canary".to_string(),
            profile_id: "profile-1".to_string(),
            browser_id: "browser-1".to_string(),
            session_name: "session-1".to_string(),
            exact_target_authenticated: true,
        };
        for (outcome, expected_error, expected_state) in [
            (
                Ok(receipt.clone()),
                None,
                AuthenticationRunState::Authenticated,
            ),
            (
                Err(AuthenticationVerifierFailure::ObservationFailed),
                Some(AuthenticationRunError::VerifierFailed),
                AuthenticationRunState::OperatorInterventionRequired,
            ),
            (
                Ok(AuthenticationVerifierReceipt {
                    exact_target_authenticated: false,
                    ..receipt
                }),
                Some(AuthenticationRunError::ExactTargetNotAuthenticated),
                AuthenticationRunState::OperatorInterventionRequired,
            ),
        ] {
            let (mut state, run_id) = aggregate_with_record(create_record("aggregate-verify"));
            let mut observation = identifier_ready_record("observation")
                .run
                .site_observation_receipts[0]
                .clone();
            observation.site_state = SiteLoginState::Authenticated;
            observation.exact_account_authenticated = true;
            state
                .observe_service_authentication_run(
                    &run_id,
                    "observe",
                    observation,
                    "2026-09-17T12:01:00Z",
                )
                .unwrap();
            let (updated, error) = state
                .verify_service_authentication_run(&run_id, "verify", &mut TestVerifier(outcome))
                .unwrap();
            assert_eq!(error, expected_error);
            assert_eq!(updated.run.state, expected_state);
            assert!(updated.run.used_operation_ids.contains("verify"));
            assert_eq!(updated.run.transition_count, 2);
            assert_eq!(state.service_authentication_run(&run_id), Some(&updated));
        }
    }

    #[test]
    fn aggregate_cancellation_returns_stored_record_and_preserves_pending_effect() {
        let (mut state, run_id) = aggregate_with_record(create_record("aggregate-cancel"));
        state
            .reserve_service_authentication_effect(
                &run_id,
                "effect",
                AuthenticationActionKind::SubmitAccountIdentifier,
                "state-1",
                "2026-09-17T12:01:00Z",
                "2026-09-17T12:01:00Z",
            )
            .unwrap();
        let updated = state
            .cancel_service_authentication_run(&run_id, "cancel")
            .unwrap();
        assert_eq!(updated.run.state, AuthenticationRunState::Cancelled);
        assert!(updated.pending_effect.is_some());
        assert_eq!(state.service_authentication_run(&run_id), Some(&updated));
        assert_eq!(
            state.cancel_service_authentication_run(&run_id, "cancel-again"),
            Err(ServiceAuthenticationRunStateError::Envelope(
                ServiceAuthenticationRunError::CancelFailed(
                    AuthenticationRunError::UnexpectedState
                )
            ))
        );
        assert_eq!(state.service_authentication_run(&run_id), Some(&updated));
    }
}
