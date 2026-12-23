//! Durable public custody for response-only authentication runs.
//!
//! This module accepts only opaque references and exact retained-tab identity.
//! It intentionally does not accept selectors, usernames, passwords, one-time
//! codes, message bodies, verification URLs, or generic UI recipes.

use super::action_runtime::runtime::{validate_service_tab_handle_route_for_daemon, DaemonState};
use super::authentication_run::{
    AuthenticationActionFailure, AuthenticationActionKind, AuthenticationActionReceipt,
    AuthenticationChallengeChannel, AuthenticationRunBinding, AuthenticationRunState,
    AuthenticationVerificationContext, AuthenticationVerifier, AuthenticationVerifierFailure,
    AuthenticationVerifierReceipt, ProviderWatchReceipt, SiteLoginActionReceipt,
    SiteLoginObservationReceipt, SiteLoginState,
};
use super::browser::WaitUntil;
use super::service_challenge_task::{admit_challenge_consumer, AUTHENTICATION_CHALLENGE_INTENT_ID};
use super::service_model::{LeaseState, ServiceState, ServiceTabHandle};
use super::service_store::{
    JsonServiceStateStore, LockedServiceStateRepository, ServiceStateRepository,
};
use super::site_login_recipe::{
    classify_site_page, load_site_login_recipe, login_entry_fallback_url, site_login_recipe_digest,
    PasswordValueSource, SiteLoginRecipe, SitePageEvidence,
};
use super::{auth, interaction};
use agent_browser_challenge_control::ChallengeConsumerKind;
use agent_browser_service_model::{
    project_service_authentication_run, AuthenticationJourneyRole,
    ServiceAuthenticationRunCompletion, ServiceAuthenticationRunRecord,
    ServiceAuthenticationRunStartDecision, ServiceAuthenticationRunStartInput,
};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::env;
use std::time::Duration as StdDuration;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthenticationRunStartIntent {
    service_name: String,
    agent_name: String,
    task_name: String,
    principal_id: String,
    target_service_id: String,
    account_ref: String,
    organization_ref: String,
    challenge_provider_id: String,
    challenge_provider_tenant_ref: String,
    challenge_provider_account_ref: String,
    profile_id: String,
    browser_id: String,
    session_name: String,
    site_recipe_id: String,
    policy_digest: String,
    idempotency_key: String,
    challenge_task_id: Option<String>,
    site_policy_id: Option<String>,
    deadline_ms: u64,
    max_transitions: u32,
    supplied_handle: ServiceTabHandle,
}

fn canonical_sha256(value: &impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| format!("authentication_run_hash_failed:{error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn required_string(command: &Value, field: &str) -> Result<String, String> {
    command
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            let code = match field {
                "accountRef" => "authentication_run_account_ref_required",
                "agentName" => "authentication_run_agent_name_required",
                "authenticationRunId" => "authentication_run_authentication_run_id_required",
                "browserId" => "authentication_run_browser_id_required",
                "challengeProviderAccountRef" => {
                    "authentication_run_challenge_provider_account_ref_required"
                }
                "challengeProviderId" => "authentication_run_challenge_provider_id_required",
                "challengeProviderTenantRef" => {
                    "authentication_run_challenge_provider_tenant_ref_required"
                }
                "idempotencyKey" => "authentication_run_idempotency_key_required",
                "operationId" => "authentication_run_operation_id_required",
                "organizationRef" => "authentication_run_organization_ref_required",
                "policyDigest" => "authentication_run_policy_digest_required",
                "profileId" => "authentication_run_profile_id_required",
                "serviceName" => "authentication_run_service_name_required",
                "sessionName" => "authentication_run_session_name_required",
                "siteRecipeId" => "authentication_run_site_recipe_id_required",
                "targetServiceId" => "authentication_run_target_service_id_required",
                "taskName" => "authentication_run_task_name_required",
                _ => "authentication_run_argument_required",
            };
            format!("{code}:field={field}")
        })
}

fn optional_string(command: &Value, field: &str) -> Result<Option<String>, String> {
    match command.get(field) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .map(Some)
            .ok_or_else(|| {
                let code = match field {
                    "challengeTaskId" => "authentication_run_challenge_task_id_invalid",
                    "sitePolicyId" => "authentication_run_site_policy_id_invalid",
                    _ => "authentication_run_argument_invalid",
                };
                format!("{code}:field={field}")
            }),
    }
}

fn caller_principal(command: &Value) -> Result<String, String> {
    command
        .get("clientSubjectId")
        .or_else(|| command.get("callerId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "authentication_run_caller_principal_required".to_string())
}

fn parse_start_intent(command: &Value) -> Result<AuthenticationRunStartIntent, String> {
    for forbidden in [
        "username",
        "password",
        "otp",
        "code",
        "messageBody",
        "verificationUrl",
        "selector",
        "uiAction",
        "expression",
        "script",
    ] {
        if command.get(forbidden).is_some() {
            return Err(format!("authentication_run_forbidden_field:{forbidden}"));
        }
    }
    let policy_digest = required_string(command, "policyDigest")?;
    if policy_digest.len() != 64 || !policy_digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("authentication_run_policy_digest_invalid".to_string());
    }
    let deadline_ms = command
        .get("deadlineMs")
        .and_then(Value::as_u64)
        .filter(|value| (1_000..=600_000).contains(value))
        .ok_or_else(|| "authentication_run_deadline_invalid".to_string())?;
    let max_transitions = command
        .get("maxTransitions")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| (1..=64).contains(value))
        .ok_or_else(|| "authentication_run_transition_budget_invalid".to_string())?;
    let supplied_handle: ServiceTabHandle = serde_json::from_value(
        command
            .get("serviceTabHandle")
            .cloned()
            .ok_or_else(|| "authentication_run_service_tab_handle_required".to_string())?,
    )
    .map_err(|error| format!("authentication_run_service_tab_handle_invalid:{error}"))?;
    let challenge_task_id = optional_string(command, "challengeTaskId")?;
    let site_policy_id = optional_string(command, "sitePolicyId")?;
    let challenge_fields = [challenge_task_id.is_some(), site_policy_id.is_some()];
    if challenge_fields.iter().any(|present| *present)
        && !challenge_fields.iter().all(|present| *present)
    {
        return Err("authentication_run_challenge_admission_incomplete".to_string());
    }
    let intent = AuthenticationRunStartIntent {
        service_name: required_string(command, "serviceName")?,
        agent_name: required_string(command, "agentName")?,
        task_name: required_string(command, "taskName")?,
        principal_id: caller_principal(command)?,
        target_service_id: required_string(command, "targetServiceId")?,
        account_ref: required_string(command, "accountRef")?,
        organization_ref: required_string(command, "organizationRef")?,
        challenge_provider_id: required_string(command, "challengeProviderId")?,
        challenge_provider_tenant_ref: required_string(command, "challengeProviderTenantRef")?,
        challenge_provider_account_ref: required_string(command, "challengeProviderAccountRef")?,
        profile_id: required_string(command, "profileId")?,
        browser_id: required_string(command, "browserId")?,
        session_name: required_string(command, "sessionName")?,
        site_recipe_id: required_string(command, "siteRecipeId")?,
        policy_digest: policy_digest.to_ascii_lowercase(),
        idempotency_key: required_string(command, "idempotencyKey")?,
        challenge_task_id,
        site_policy_id,
        deadline_ms,
        max_transitions,
        supplied_handle,
    };
    let recipe = load_site_login_recipe(&intent.site_recipe_id)?;
    if recipe.target_service_id != intent.target_service_id {
        return Err("authentication_run_recipe_target_mismatch".to_string());
    }
    if intent.challenge_provider_id != "im-receipts" {
        return Err("authentication_run_challenge_provider_unsupported".to_string());
    }
    if site_login_recipe_digest(&intent.site_recipe_id)? != intent.policy_digest {
        return Err("authentication_run_policy_digest_mismatch".to_string());
    }
    Ok(intent)
}

fn exact_handle_binding(
    intent: &AuthenticationRunStartIntent,
    current: &ServiceTabHandle,
) -> Result<AuthenticationRunBinding, String> {
    let supplied = &intent.supplied_handle;
    let checks = [
        (supplied.valid, "supplied_valid"),
        (current.valid, "current_valid"),
        (
            supplied.browser_id == intent.browser_id,
            "requested_browser_id",
        ),
        (
            supplied.session_name.as_deref() == Some(intent.session_name.as_str()),
            "requested_session_name",
        ),
        (
            supplied.profile_id.as_deref() == Some(intent.profile_id.as_str()),
            "requested_profile_id",
        ),
        (supplied.browser_id == current.browser_id, "browser_id"),
        (
            supplied.session_name == current.session_name,
            "session_name",
        ),
        (supplied.tab_id == current.tab_id, "tab_id"),
        (supplied.target_id == current.target_id, "target_id"),
        (supplied.profile_id == current.profile_id, "profile_id"),
        (supplied.lease_id == current.lease_id, "lease_id"),
        (
            supplied.owner_session_id == current.owner_session_id,
            "owner_session_id",
        ),
        (
            authentication_task_lease_is_controlled(current.lease_state),
            "controlled_lease",
        ),
        (
            current.trace_filter.service_name.as_deref() == Some(&intent.service_name),
            "service_name",
        ),
        (
            current.trace_filter.agent_name.as_deref() == Some(&intent.agent_name),
            "agent_name",
        ),
        (
            current.trace_filter.task_name.as_deref() == Some(&intent.task_name),
            "task_name",
        ),
        (
            current
                .profile_access
                .as_ref()
                .and_then(|access| access.subject_id.as_deref())
                == Some(&intent.principal_id),
            "principal_id",
        ),
    ];
    if let Some((_, axis)) = checks.into_iter().find(|(matched, _)| !matched) {
        return Err(format!(
            "authentication_run_service_tab_handle_mismatch:{axis}"
        ));
    }
    Ok(AuthenticationRunBinding {
        service_id: intent.service_name.clone(),
        agent_id: intent.agent_name.clone(),
        task_id: intent.task_name.clone(),
        principal_id: intent.principal_id.clone(),
        target_service_id: intent.target_service_id.clone(),
        target_account_ref: intent.account_ref.clone(),
        target_organization_ref: intent.organization_ref.clone(),
        challenge_provider_id: intent.challenge_provider_id.clone(),
        challenge_provider_tenant_ref: intent.challenge_provider_tenant_ref.clone(),
        challenge_provider_account_ref: intent.challenge_provider_account_ref.clone(),
        profile_id: current
            .profile_id
            .clone()
            .ok_or_else(|| "authentication_run_profile_missing".to_string())?,
        browser_id: current.browser_id.clone(),
        session_name: current
            .session_name
            .clone()
            .ok_or_else(|| "authentication_run_session_missing".to_string())?,
        login_tab_id: current.tab_id.clone(),
        site_recipe_id: intent.site_recipe_id.clone(),
        policy_digest: intent.policy_digest.clone(),
    })
}

fn authentication_task_lease_is_controlled(lease_state: Option<LeaseState>) -> bool {
    matches!(
        lease_state,
        Some(LeaseState::Shared | LeaseState::Exclusive)
    )
}

fn start_run_in_state(
    state: &mut ServiceState,
    intent: AuthenticationRunStartIntent,
    created_at: &str,
) -> Result<(ServiceAuthenticationRunRecord, bool), String> {
    let current = state
        .service_tab_handle(&intent.supplied_handle.tab_id)
        .ok_or_else(|| "authentication_run_service_tab_handle_missing".to_string())?;
    let binding = exact_handle_binding(&intent, &current)?;
    let decision = state
        .prepare_service_authentication_run_start(ServiceAuthenticationRunStartInput {
            binding,
            idempotency_key: intent.idempotency_key.clone(),
            challenge_task_id: intent.challenge_task_id.clone(),
            site_policy_id: intent.site_policy_id.clone(),
            deadline_ms: intent.deadline_ms,
            max_transitions: intent.max_transitions,
            current_service_tab_handle: current.clone(),
            created_at: created_at.to_string(),
        })
        .map_err(|error| error.cli_message())?;
    let prepared = match decision {
        ServiceAuthenticationRunStartDecision::Replayed(existing) => {
            return Ok((*existing, true));
        }
        ServiceAuthenticationRunStartDecision::Create(prepared) => *prepared,
    };
    let challenge_consumer_admission = match (
        intent.challenge_task_id.as_deref(),
        intent.site_policy_id.as_deref(),
    ) {
        (Some(challenge_task_id), Some(site_policy_id)) => Some(admit_challenge_consumer(
            state,
            challenge_task_id,
            &intent.principal_id,
            &current,
            site_policy_id,
            AUTHENTICATION_CHALLENGE_INTENT_ID,
            &prepared.idempotency_key_sha256,
            ChallengeConsumerKind::Authentication,
        )?),
        (None, None) => None,
        _ => return Err("authentication_run_challenge_admission_incomplete".to_string()),
    };
    let record = state
        .complete_service_authentication_run_start(prepared, challenge_consumer_admission)
        .map_err(|error| error.cli_message())?;
    Ok((record, false))
}

fn caller_owns_run(command: &Value, record: &ServiceAuthenticationRunRecord) -> Result<(), String> {
    let binding = &record.run.binding;
    let matches = required_string(command, "serviceName")? == binding.service_id
        && required_string(command, "agentName")? == binding.agent_id
        && required_string(command, "taskName")? == binding.task_id
        && caller_principal(command)? == binding.principal_id;
    if matches {
        Ok(())
    } else {
        Err("authentication_run_caller_mismatch".to_string())
    }
}

fn run_projection(record: &ServiceAuthenticationRunRecord, replayed: bool) -> Value {
    serde_json::to_value(project_service_authentication_run(record, replayed))
        .expect("service authentication projection must serialize")
}

/// The role is only a status hint. Recheck ownership on the durable write
/// before an action, even for an apparently uncontested participant.
fn journey_projection(
    state: &ServiceState,
    record: &ServiceAuthenticationRunRecord,
    replayed: bool,
) -> Value {
    let mut result = run_projection(record, replayed);
    result["journeyRole"] = json!(state.authentication_journey_role(record));
    result
}

fn qualified_run_time(
    record: &ServiceAuthenticationRunRecord,
) -> Result<agent_browser_service_model::ServiceTimeOrigin, String> {
    // Pending original effects outrank time availability and remain non-replayable.
    if project_service_authentication_run(record, false).effect_pending {
        return Err("authentication_run_effect_outcome_unknown".into());
    }
    if record.deadline_origin.is_none() || record.relative_deadline_ms.is_none() {
        return Err("authentication_run_deadline_origin_unqualified".into());
    }
    let now = crate::connection::stable_time::authority_now()?.service_origin()?;
    record.require_qualified_deadline(&now)?;
    Ok(now)
}

fn qualified_timestamp(
    now: &agent_browser_service_model::ServiceTimeOrigin,
) -> Result<String, String> {
    chrono::DateTime::from_timestamp_millis(now.latest_utc_ms as i64)
        .map(|time| time.to_rfc3339())
        .ok_or_else(|| "authentication_run_observed_at_invalid".into())
}

fn require_live_run(record: &ServiceAuthenticationRunRecord) -> Result<(), String> {
    qualified_run_time(record).map(|_| ())
}

fn exact_current_handle(
    state: &ServiceState,
    record: &ServiceAuthenticationRunRecord,
) -> Result<ServiceTabHandle, String> {
    let current = state
        .service_tab_handle(&record.run.binding.login_tab_id)
        .ok_or_else(|| "authentication_run_service_tab_handle_missing".to_string())?;
    let expected = &record.service_tab_handle;
    let matches = current.valid
        && current.browser_id == expected.browser_id
        && current.session_name == expected.session_name
        && current.tab_id == expected.tab_id
        && current.target_id == expected.target_id
        && current.profile_id == expected.profile_id
        && current.lease_id == expected.lease_id
        && current.owner_session_id == expected.owner_session_id
        && current.trace_filter.service_name == expected.trace_filter.service_name
        && current.trace_filter.agent_name == expected.trace_filter.agent_name
        && current.trace_filter.task_name == expected.trace_filter.task_name
        && authentication_task_lease_is_controlled(current.lease_state)
        && record.matches_current_access_scope(&current)
        && current.profile_access.as_ref().is_some_and(|access| {
            access.connection_state == agent_browser_service_model::ProfileConnectionState::Active
                && state
                    .profiles
                    .get(&record.run.binding.profile_id)
                    .and_then(|profile| profile.access_policy.as_ref())
                    .is_none_or(|policy| {
                        policy.revision == access.parent_policy_revision
                            && policy.state
                                == agent_browser_service_model::ProfileAccessPolicyState::Active
                    })
        });
    if !matches {
        return Err("authentication_run_service_tab_handle_changed".to_string());
    }
    Ok(current)
}

fn exact_daemon_target<'a>(
    daemon: &DaemonState,
    handle: &'a ServiceTabHandle,
) -> Result<&'a str, String> {
    let handle_value = serde_json::to_value(handle)
        .map_err(|error| format!("authentication_run_handle_encode_failed:{error}"))?;
    let handle_map = handle_value
        .as_object()
        .ok_or_else(|| "authentication_run_handle_invalid".to_string())?;
    validate_service_tab_handle_route_for_daemon(handle_map, daemon)?;
    handle
        .target_id
        .as_deref()
        .ok_or_else(|| "authentication_run_target_missing".to_string())
}

async fn select_exact_run_target(
    daemon: &mut DaemonState,
    handle: &ServiceTabHandle,
    role: AuthenticationJourneyRole,
) -> Result<(), String> {
    let target_id = exact_daemon_target(daemon, handle)?;
    let manager = daemon
        .browser
        .as_mut()
        .ok_or_else(|| "authentication_run_retained_browser_not_running".to_string())?;
    if manager.active_target_id().ok() != Some(target_id) {
        if role == AuthenticationJourneyRole::Verify {
            manager.bind_observation_target(target_id).await?;
        } else {
            manager.tab_switch_target_id(target_id).await?;
        }
    }
    if manager.active_target_id().ok() != Some(target_id) {
        return Err("authentication_run_target_selection_unproven".to_string());
    }
    Ok(())
}

async fn observe_page(
    daemon: &mut DaemonState,
    recipe: &SiteLoginRecipe,
) -> Result<SitePageEvidence, String> {
    let selectors = json!({
        "identifier": recipe.identifier.field_selectors,
        "password": recipe.password.field_selectors,
        "smsOtp": recipe.sms_otp.field_selectors,
        "buttonLabels": recipe.identifier.submit_labels.iter()
            .chain(recipe.password.submit_labels.iter())
            .chain(recipe.sms_otp.submit_labels.iter())
            .cloned().collect::<Vec<_>>(),
    });
    let selectors_json = serde_json::to_string(&selectors)
        .map_err(|error| format!("authentication_run_probe_encode_failed:{error}"))?;
    let script = format!(
        r#"(() => {{
          const recipe = {selectors_json};
          const visible = (el) => {{
            if (!el) return false;
            const r = el.getBoundingClientRect();
            const s = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && s.display !== 'none' &&
              s.visibility !== 'hidden' && !el.disabled;
          }};
          const first = (items) => items.find((selector) => {{
            try {{ return visible(document.querySelector(selector)); }} catch {{ return false; }}
          }}) || null;
          const allowed = new Set(recipe.buttonLabels);
          const labels = [...document.querySelectorAll('button,input[type=submit],[role=button]')]
            .filter(visible)
            .map((el) => (el.innerText || el.value || el.getAttribute('aria-label') || '').trim())
            .filter((label) => allowed.has(label));
          return {{
            url: location.href,
            title: document.title,
            identifierSelector: first(recipe.identifier),
            passwordSelector: first(recipe.password),
            smsOtpSelector: first(recipe.smsOtp),
            visibleButtonLabels: [...new Set(labels)].sort()
          }};
        }})()"#
    );
    let manager = daemon
        .browser
        .as_ref()
        .ok_or_else(|| "authentication_run_retained_browser_not_running".to_string())?;
    let value = manager.evaluate_with_timeout(&script, 5_000).await?;
    serde_json::from_value(value)
        .map_err(|error| format!("authentication_run_probe_invalid:{error}"))
}

async fn click_exact_label(daemon: &mut DaemonState, labels: &[String]) -> Result<(), String> {
    let labels_json = serde_json::to_string(labels)
        .map_err(|error| format!("authentication_run_labels_encode_failed:{error}"))?;
    let script = format!(
        r#"(() => {{
          const allowed = new Set({labels_json});
          const visible = (el) => {{
            const r = el.getBoundingClientRect(); const s = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && s.display !== 'none' &&
              s.visibility !== 'hidden' && !el.disabled;
          }};
          const matches = [...document.querySelectorAll('button,input[type=submit],[role=button]')]
            .filter(visible)
            .filter((el) => allowed.has((el.innerText || el.value || el.getAttribute('aria-label') || '').trim()));
          if (matches.length !== 1) return {{clicked: false, matchCount: matches.length}};
          matches[0].focus(); matches[0].click();
          return {{clicked: true, matchCount: 1}};
        }})()"#
    );
    let value = daemon
        .browser
        .as_ref()
        .ok_or_else(|| "authentication_run_retained_browser_not_running".to_string())?
        .evaluate_with_timeout(&script, 5_000)
        .await?;
    if value.get("clicked").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "authentication_run_submit_control_ambiguous:{}",
            value.get("matchCount").and_then(Value::as_u64).unwrap_or(0)
        ));
    }
    Ok(())
}

async fn fill_and_submit(
    daemon: &mut DaemonState,
    selector: &str,
    value: &str,
    labels: &[String],
) -> Result<(), String> {
    let manager = daemon
        .browser
        .as_ref()
        .ok_or_else(|| "authentication_run_retained_browser_not_running".to_string())?;
    let session_id = manager.active_session_id()?.to_string();
    interaction::fill(
        &manager.client,
        &session_id,
        &daemon.ref_map,
        selector,
        value,
        &daemon.iframe_sessions,
    )
    .await?;
    click_exact_label(daemon, labels).await
}

async fn submit_browser_autofilled_password(
    daemon: &mut DaemonState,
    selector: &str,
    labels: &[String],
) -> Result<(), String> {
    let selector_json = serde_json::to_string(selector)
        .map_err(|error| format!("authentication_run_selector_encode_failed:{error}"))?;
    let labels_json = serde_json::to_string(labels)
        .map_err(|error| format!("authentication_run_labels_encode_failed:{error}"))?;
    let script = format!(
        r#"(async () => {{
          const selector = {selector_json};
          const allowed = new Set({labels_json});
          const visible = (el) => {{
            if (!el) return false;
            const r = el.getBoundingClientRect(); const s = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && s.display !== 'none' &&
              s.visibility !== 'hidden' && !el.disabled;
          }};
          const fields = [...document.querySelectorAll(selector)].filter(visible);
          if (fields.length !== 1 || !(fields[0] instanceof HTMLInputElement) ||
              fields[0].type !== 'password') {{
            return {{submitted: false, fieldCount: fields.length,
              passwordPresent: false, submitMatchCount: 0}};
          }}
          const field = fields[0];
          field.focus();
          for (let attempt = 0; attempt < 20 && field.value.length === 0; attempt++) {{
            await new Promise((resolve) => setTimeout(resolve, 100));
          }}
          const passwordPresent = field.value.length > 0;
          if (!passwordPresent) return {{submitted: false, fieldCount: 1,
            passwordPresent: false, submitMatchCount: 0}};
          const matches = [...document.querySelectorAll('button,input[type=submit],[role=button]')]
            .filter(visible)
            .filter((el) => allowed.has((el.innerText || el.value || el.getAttribute('aria-label') || '').trim()));
          if (matches.length !== 1) return {{submitted: false, fieldCount: 1,
            passwordPresent: true, submitMatchCount: matches.length}};
          matches[0].focus(); matches[0].click();
          return {{submitted: true, fieldCount: 1, passwordPresent: true,
            submitMatchCount: 1}};
        }})()"#
    );
    let value = daemon
        .browser
        .as_ref()
        .ok_or_else(|| "authentication_run_retained_browser_not_running".to_string())?
        .evaluate_with_timeout(&script, 5_000)
        .await?;
    if value.get("submitted").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    if value.get("passwordPresent").and_then(Value::as_bool) != Some(true) {
        return Err("authentication_run_browser_autofill_password_missing".to_string());
    }
    Err(format!(
        "authentication_run_submit_control_ambiguous:{}",
        value
            .get("submitMatchCount")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasswordSubmissionSource {
    Vault,
    BrowserAutofill,
}

const BROWSER_AUTOFILL_VAULT_MARKER: &str = "__AGENT_BROWSER_BROWSER_AUTOFILL__";

impl PasswordSubmissionSource {
    fn provider_id(self) -> &'static str {
        match self {
            Self::Vault => "agent-browser.bill-login-v1.vault+im-receipts",
            Self::BrowserAutofill => {
                "agent-browser.bill-login-v1.browser-autofill+vault-identifier+im-receipts"
            }
        }
    }
}

fn password_submission_source(
    recipe: &SiteLoginRecipe,
    vault_password: &str,
) -> PasswordSubmissionSource {
    if vault_password == BROWSER_AUTOFILL_VAULT_MARKER
        && recipe.password_value_source == PasswordValueSource::VaultOrBrowserAutofill
    {
        PasswordSubmissionSource::BrowserAutofill
    } else {
        PasswordSubmissionSource::Vault
    }
}

struct OneShotVerifier(Result<AuthenticationVerifierReceipt, AuthenticationVerifierFailure>);
impl AuthenticationVerifier for OneShotVerifier {
    fn verify(
        &mut self,
        _context: &AuthenticationVerificationContext<'_>,
    ) -> Result<AuthenticationVerifierReceipt, AuthenticationVerifierFailure> {
        std::mem::replace(
            &mut self.0,
            Err(AuthenticationVerifierFailure::ObservationFailed),
        )
    }
}

fn deterministic_watch_id(run_id: &str) -> String {
    let digest = Sha256::digest(format!("{run_id}:im-receipts:sms-otp").as_bytes());
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        u32::from_be_bytes(bytes[0..4].try_into().expect("four bytes")),
        u16::from_be_bytes(bytes[4..6].try_into().expect("two bytes")),
        u16::from_be_bytes(bytes[6..8].try_into().expect("two bytes")),
        u16::from_be_bytes(bytes[8..10].try_into().expect("two bytes")),
        u64::from_be_bytes([
            0, 0, bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ])
    )
}

fn im_receipts_url(binding: &AuthenticationRunBinding, path: &str) -> Result<Url, String> {
    let raw = env::var("IM_RECEIPTS_LOCAL_API_BASE_URL")
        .map_err(|_| "authentication_run_im_receipts_base_url_missing".to_string())?;
    let mut base = Url::parse(&raw)
        .map_err(|_| "authentication_run_im_receipts_base_url_invalid".to_string())?;
    let loopback = base
        .host_str()
        .is_some_and(|host| matches!(host, "127.0.0.1" | "localhost" | "::1"));
    if base.scheme() != "http"
        || !loopback
        || !base.username().is_empty()
        || base.password().is_some()
    {
        return Err("authentication_run_im_receipts_base_url_not_loopback".to_string());
    }
    base.set_path(path);
    base.set_query(None);
    base.query_pairs_mut()
        .append_pair("tenant", &binding.challenge_provider_tenant_ref)
        .append_pair("service", "google_messages")
        .append_pair("account", &binding.challenge_provider_account_ref);
    Ok(base)
}

async fn im_receipts_request(
    method: reqwest::Method,
    binding: &AuthenticationRunBinding,
    path: &str,
    body: Option<Value>,
    sealed: bool,
) -> Result<Value, String> {
    let url = im_receipts_url(binding, path)?;
    let client = reqwest::Client::builder()
        .timeout(StdDuration::from_secs(10))
        .build()
        .map_err(|_| "authentication_run_im_receipts_client_failed".to_string())?;
    let mut request = client.request(method, url);
    if let Some(body) = body {
        request = request.json(&body);
    }
    if sealed {
        let capability = env::var("IM_RECEIPTS_SEALED_AUTH_CAPABILITY")
            .map_err(|_| "authentication_run_im_receipts_capability_missing".to_string())?;
        if capability.len() < 32 {
            return Err("authentication_run_im_receipts_capability_invalid".to_string());
        }
        request = request.bearer_auth(capability);
    }
    let response = request
        .send()
        .await
        .map_err(|_| "authentication_run_im_receipts_transport_failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "authentication_run_im_receipts_rejected:{}",
            response.status().as_u16()
        ));
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| "authentication_run_im_receipts_response_invalid".to_string())
}

fn watch_from_response(value: &Value) -> Result<&Value, String> {
    value
        .pointer("/data/watch")
        .ok_or_else(|| "authentication_run_im_receipts_watch_missing".to_string())
}

async fn arm_im_receipts_watch(
    record: &ServiceAuthenticationRunRecord,
) -> Result<ProviderWatchReceipt, String> {
    let watch_id = deterministic_watch_id(&record.run.run_id);
    let path = "/v1/sync/urgent-auth-code-watches";
    im_receipts_request(
        reqwest::Method::POST,
        &record.run.binding,
        path,
        Some(json!({
            "watchId": watch_id,
            "supervisorRuntimeMs": 300_000,
        })),
        false,
    )
    .await?;
    let status_path = format!("/v1/sync/urgent-auth-code-watches/{watch_id}");
    loop {
        let status = im_receipts_request(
            reqwest::Method::GET,
            &record.run.binding,
            &status_path,
            None,
            false,
        )
        .await?;
        let watch = watch_from_response(&status)?;
        match watch.get("phase").and_then(Value::as_str) {
            Some("live_armed") => {
                return Ok(ProviderWatchReceipt {
                    provider_id: "im-receipts".to_string(),
                    watch_id: watch_id.clone(),
                    delivery_fence_id: format!("im-watch:{watch_id}"),
                    ready_before_delivery: true,
                });
            }
            Some("terminal") => {
                return Err("authentication_run_im_receipts_watch_terminal_before_ready".to_string())
            }
            _ => tokio::time::sleep(StdDuration::from_millis(250)).await,
        }
        require_live_run(record)?;
    }
}

async fn fence_im_receipts_watch(
    binding: &AuthenticationRunBinding,
    watch_id: &str,
) -> Result<Value, String> {
    im_receipts_request(
        reqwest::Method::POST,
        binding,
        &format!("/v1/sync/urgent-auth-code-watches/{watch_id}/fence"),
        None,
        false,
    )
    .await
}

async fn im_receipts_watch_status(
    binding: &AuthenticationRunBinding,
    watch_id: &str,
) -> Result<Value, String> {
    im_receipts_request(
        reqwest::Method::GET,
        binding,
        &format!("/v1/sync/urgent-auth-code-watches/{watch_id}"),
        None,
        false,
    )
    .await
}

async fn consume_im_receipts_code(
    record: &ServiceAuthenticationRunRecord,
    watch_id: &str,
    delivery_fence_sequence: u64,
) -> Result<String, String> {
    let response = im_receipts_request(
        reqwest::Method::POST,
        &record.run.binding,
        &format!("/v1/internal/sealed-auth/urgent-auth-code-watches/{watch_id}/consume"),
        Some(json!({
            "consumerRef": record.run.run_id,
            "deliveryFenceSequence": delivery_fence_sequence,
        })),
        true,
    )
    .await?;
    response
        .pointer("/data/code")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "authentication_run_im_receipts_code_missing".to_string())
}

fn effect_id(run_id: &str, operation_id: &str, action: AuthenticationActionKind) -> String {
    canonical_sha256(&(run_id, operation_id, action))
        .map(|digest| format!("auth-effect-{}", &digest[..24]))
        .unwrap_or_else(|_| "auth-effect-hash-failed".to_string())
}

// A resume may only inspect a completed run or verify a page. Check the switch
// when the selected transition is about to send browser input.
fn require_browser_input(command: &Value, daemon: &DaemonState) -> Result<(), String> {
    super::browser_host_control::admit_command_at(
        daemon
            .session_name
            .as_deref()
            .or(Some(daemon.session_id.as_str())),
        daemon
            .browser
            .as_ref()
            .and_then(|manager| manager.browser_pid()),
        command,
        true,
        true,
    )
    .map(|_| ())
}

fn reserve_effect(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    command: &Value,
    run_id: &str,
    operation_id: &str,
    action: AuthenticationActionKind,
    state_instance_id: &str,
) -> Result<(), String> {
    let snapshot = repository.load_snapshot()?;
    let original = snapshot
        .service_authentication_run(run_id)
        .ok_or("authentication_run_not_found")?;
    caller_owns_run(command, original)?;
    let now = qualified_run_time(original)?;
    let reserved_at = qualified_timestamp(&now)?;
    repository.mutate(|state| {
        let record = state
            .service_authentication_run(run_id)
            .ok_or_else(|| "authentication_run_not_found".to_string())?;
        caller_owns_run(command, record)?;
        record.require_qualified_deadline(&now)?;
        state
            .reserve_service_authentication_effect(
                run_id,
                operation_id,
                action,
                state_instance_id,
                &reserved_at,
                &reserved_at,
            )
            .map(|_| ())
            .map_err(|error| error.cli_message(""))
    })
}

async fn navigate_authentication_entry(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    command: &Value,
    daemon: &mut DaemonState,
    run_id: &str,
    operation_id: &str,
    login_url: &str,
) -> Result<(), String> {
    require_browser_input(command, daemon)?;
    reserve_effect(
        repository,
        command,
        run_id,
        operation_id,
        AuthenticationActionKind::NavigateLoginEntry,
        "login-entry",
    )?;
    {
        // Check the last committed caller, route and deadline under the state
        // fence. The pending reservation then holds the journey across CDP I/O.
        let held = repository.hold_snapshot_for_effect()?;
        let record = held
            .state
            .service_authentication_run(run_id)
            .ok_or("authentication_run_not_found")?;
        caller_owns_run(command, record)?;
        let handle = exact_current_handle(&held.state, record)?;
        exact_daemon_target(daemon, &handle)?;
        let now = crate::connection::stable_time::authority_now()?.service_origin()?;
        record.require_reserved_entry_navigation(operation_id, &now)?;
    }
    let manager = daemon
        .browser
        .as_mut()
        .ok_or("authentication_run_retained_browser_not_running")?;
    manager.navigate(login_url, WaitUntil::Load).await?;
    repository.mutate(|state| state.complete_authentication_entry_navigation(run_id, operation_id))
}

async fn resume_authentication_run(
    command: &Value,
    daemon: &mut DaemonState,
) -> Result<Value, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    let run_id = required_string(command, "authenticationRunId")?;
    let operation_id = required_string(command, "operationId")?;
    let mut snapshot = repository.load_snapshot()?;
    let record = snapshot
        .service_authentication_run(&run_id)
        .cloned()
        .ok_or_else(|| "authentication_run_not_found".to_string())?;
    caller_owns_run(command, &record)?;
    if project_service_authentication_run(&record, false).effect_pending {
        return Err("authentication_run_effect_outcome_unknown".into());
    }
    if record.run.used_operation_ids.contains(&operation_id)
        || matches!(
            record.run.state,
            AuthenticationRunState::Authenticated
                | AuthenticationRunState::OperatorInterventionRequired
                | AuthenticationRunState::Blocked
                | AuthenticationRunState::Failed
                | AuthenticationRunState::Cancelled
        )
    {
        return Ok(run_projection(&record, true));
    }
    require_live_run(&record)?;
    if snapshot.authentication_journey_role(&record) == AuthenticationJourneyRole::Waiting {
        repository.mutate(|state| {
            let follower = state
                .service_authentication_run(&run_id)
                .ok_or("authentication_run_not_found")?;
            caller_owns_run(command, follower)?;
            let now = qualified_run_time(follower)?;
            let handle = exact_current_handle(state, follower)?;
            exact_daemon_target(daemon, &handle)?;
            state.retire_expired_authentication_predecessors(&run_id, &now)
        })?;
        snapshot = repository.load_snapshot()?;
    }
    let record = snapshot
        .service_authentication_run(&run_id)
        .cloned()
        .ok_or("authentication_run_not_found")?;
    let role = snapshot.authentication_journey_role(&record);
    match role {
        AuthenticationJourneyRole::Finished => return Ok(run_projection(&record, true)),
        AuthenticationJourneyRole::Waiting | AuthenticationJourneyRole::Reconcile => {
            return Ok(journey_projection(&snapshot, &record, false))
        }
        AuthenticationJourneyRole::Verify
            if !matches!(
                record.run.state,
                AuthenticationRunState::Ready | AuthenticationRunState::Verifying
            ) =>
        {
            return Err("authentication_run_verification_pending".into())
        }
        _ => {}
    }
    let current_handle = exact_current_handle(&snapshot, &record)?;
    let recipe = load_site_login_recipe(&record.run.binding.site_recipe_id)?;
    if site_login_recipe_digest(&recipe.recipe_id)? != record.run.binding.policy_digest {
        return Err("authentication_run_policy_digest_changed".to_string());
    }
    if role == AuthenticationJourneyRole::Owner
        && record.owner_browser_work_unstarted()
        && daemon.browser.is_some()
    {
        repository.mutate(|state| {
            let current = state
                .service_authentication_run(&run_id)
                .ok_or("authentication_run_not_found")?;
            caller_owns_run(command, current)?;
            let handle = exact_current_handle(state, current)?;
            exact_daemon_target(daemon, &handle)?;
            let now = qualified_run_time(current)?;
            state.admit_authentication_owner_browser_work(&run_id, &now)
        })?;
    }
    select_exact_run_target(daemon, &current_handle, role).await?;

    match record.run.state {
        AuthenticationRunState::Ready => {
            if record
                .run
                .site_observation_receipts
                .last()
                .is_some_and(|receipt| receipt.site_state == SiteLoginState::SmsOtpForm)
            {
                return Err("authentication_run_sms_provider_unavailable".to_string());
            }
            let mut evidence = observe_page(daemon, &recipe).await?;
            if let Some(login_url) = login_entry_fallback_url(&recipe, &evidence)
                .filter(|_| role == AuthenticationJourneyRole::Owner)
            {
                navigate_authentication_entry(
                    &repository,
                    command,
                    daemon,
                    &run_id,
                    &operation_id,
                    login_url,
                )
                .await?;
                evidence = observe_page(daemon, &recipe).await?;
            }
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            if role == AuthenticationJourneyRole::Verify
                && (classified.state != SiteLoginState::Authenticated
                    || !classified.exact_organization_authenticated)
            {
                return Err("authentication_run_verification_pending".into());
            }
            let receipt = SiteLoginObservationReceipt {
                observer_id: "agent-browser.bill-login-v1.page-observer".to_string(),
                target_service_id: record.run.binding.target_service_id.clone(),
                target_account_ref: record.run.binding.target_account_ref.clone(),
                profile_id: record.run.binding.profile_id.clone(),
                browser_id: record.run.binding.browser_id.clone(),
                session_name: record.run.binding.session_name.clone(),
                tab_id: record.run.binding.login_tab_id.clone(),
                origin_verified: classified.origin_verified,
                page_state_fresh: true,
                site_state: classified.state,
                state_instance_id: classified.state_instance_id,
                exact_account_authenticated: classified.exact_organization_authenticated,
                browser_chrome_semantics_used: false,
            };
            let now = qualified_run_time(&record)?;
            let observed_at = qualified_timestamp(&now)?;
            let updated = repository.mutate(|state| {
                let current = state
                    .service_authentication_run(&run_id)
                    .ok_or_else(|| "authentication_run_not_found".to_string())?;
                caller_owns_run(command, current)?;
                current.require_qualified_deadline(&now)?;
                state
                    .observe_service_authentication_run(
                        &run_id,
                        &operation_id,
                        receipt.clone(),
                        &observed_at,
                    )
                    .map_err(|error| error.cli_message("authentication_run_observe_failed"))
            })?;
            Ok(run_projection(&updated, false))
        }
        AuthenticationRunState::AwaitingIdentifier => {
            let evidence = observe_page(daemon, &recipe).await?;
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            let expected = record
                .run
                .site_observation_receipts
                .last()
                .ok_or_else(|| "authentication_run_site_observation_missing".to_string())?;
            if classified.state != SiteLoginState::IdentifierForm
                || classified.state_instance_id != expected.state_instance_id
            {
                return Err("authentication_run_site_state_changed".to_string());
            }
            let selector = evidence
                .identifier_selector
                .ok_or_else(|| "authentication_run_identifier_field_missing".to_string())?;
            require_browser_input(command, daemon)?;
            let credentials = auth::credentials_get_full(&record.run.binding.target_account_ref)?;
            reserve_effect(
                &repository,
                command,
                &run_id,
                &operation_id,
                AuthenticationActionKind::SubmitAccountIdentifier,
                &classified.state_instance_id,
            )?;
            let outcome = fill_and_submit(
                daemon,
                &selector,
                &credentials.username,
                &recipe.identifier.submit_labels,
            )
            .await;
            let action_result = outcome.map(|_| SiteLoginActionReceipt {
                provider_id: "agent-browser.bill-login-v1.vault".to_string(),
                effect_id: effect_id(
                    &run_id,
                    &operation_id,
                    AuthenticationActionKind::SubmitAccountIdentifier,
                ),
                action: AuthenticationActionKind::SubmitAccountIdentifier,
                state_instance_id: classified.state_instance_id.clone(),
                response_only_material_consumption: true,
                secret_material_exposed: false,
                browser_chrome_semantics_used: false,
                persistence_verified: false,
            });
            complete_site_action(
                &repository,
                command,
                &run_id,
                &operation_id,
                AuthenticationActionKind::SubmitAccountIdentifier,
                action_result,
            )
        }
        AuthenticationRunState::AwaitingPassword => {
            let evidence = observe_page(daemon, &recipe).await?;
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            let expected = record
                .run
                .site_observation_receipts
                .last()
                .ok_or_else(|| "authentication_run_site_observation_missing".to_string())?;
            if classified.state != SiteLoginState::PasswordForm
                || classified.state_instance_id != expected.state_instance_id
            {
                return Err("authentication_run_site_state_changed".to_string());
            }
            let watch = arm_im_receipts_watch(&record).await?;
            let challenge_id = format!("sms:{}", watch.watch_id);
            let now = qualified_run_time(&record)?;
            let observed_at = qualified_timestamp(&now)?;
            let updated = repository.mutate(|state| {
                let current = state
                    .service_authentication_run(&run_id)
                    .ok_or_else(|| "authentication_run_not_found".to_string())?;
                caller_owns_run(command, current)?;
                current.require_qualified_deadline(&now)?;
                state
                    .prepare_service_authentication_watch(
                        &run_id,
                        &operation_id,
                        &challenge_id,
                        AuthenticationChallengeChannel::SmsOtp,
                        watch.clone(),
                        &observed_at,
                    )
                    .map_err(|error| error.cli_message("authentication_run_watch_prepare_failed"))
            })?;
            Ok(run_projection(&updated, false))
        }
        AuthenticationRunState::ObservingDelivery => {
            let (challenge_id, channel, watch, delivery_triggered) = record
                .run
                .active_challenge_binding()
                .ok_or_else(|| "authentication_run_active_challenge_missing".to_string())?;
            if channel != AuthenticationChallengeChannel::SmsOtp || delivery_triggered {
                return Err("authentication_run_active_challenge_invalid".to_string());
            }
            let evidence = observe_page(daemon, &recipe).await?;
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            let expected = record
                .run
                .site_observation_receipts
                .last()
                .ok_or_else(|| "authentication_run_site_observation_missing".to_string())?;
            if classified.state != SiteLoginState::PasswordForm
                || classified.state_instance_id != expected.state_instance_id
            {
                return Err("authentication_run_site_state_changed".to_string());
            }
            let selector = evidence
                .password_selector
                .ok_or_else(|| "authentication_run_password_field_missing".to_string())?;
            require_browser_input(command, daemon)?;
            let credentials = auth::credentials_get_full(&record.run.binding.target_account_ref)?;
            reserve_effect(
                &repository,
                command,
                &run_id,
                &operation_id,
                AuthenticationActionKind::SubmitNativeStoredCredentials,
                &classified.state_instance_id,
            )?;
            let password_source = password_submission_source(&recipe, &credentials.password);
            let submission = match password_source {
                PasswordSubmissionSource::Vault => {
                    fill_and_submit(
                        daemon,
                        &selector,
                        &credentials.password,
                        &recipe.password.submit_labels,
                    )
                    .await
                }
                PasswordSubmissionSource::BrowserAutofill => {
                    submit_browser_autofilled_password(
                        daemon,
                        &selector,
                        &recipe.password.submit_labels,
                    )
                    .await
                }
            };
            let outcome = match submission {
                Ok(()) => fence_im_receipts_watch(&record.run.binding, &watch.watch_id)
                    .await
                    .map(|_| ()),
                Err(error) => Err(error),
            };
            let action_result = outcome.map(|_| AuthenticationActionReceipt {
                provider_id: password_source.provider_id().to_string(),
                effect_id: effect_id(
                    &run_id,
                    &operation_id,
                    AuthenticationActionKind::SubmitNativeStoredCredentials,
                ),
                action: AuthenticationActionKind::SubmitNativeStoredCredentials,
                native_credential_store_used: true,
                credentials_replayed: false,
                challenge_material_consumed: false,
                response_only_material_consumption: true,
                delivery_watch_ready_before_trigger: true,
                delivery_fence_id: Some(watch.delivery_fence_id.clone()),
                candidate_count: None,
                same_profile_new_tab: None,
            });
            complete_delivery_trigger_action(
                &repository,
                command,
                &run_id,
                &operation_id,
                &challenge_id,
                action_result,
            )
        }
        AuthenticationRunState::AwaitingCandidate => {
            let (challenge_id, channel, watch, delivery_triggered) = record
                .run
                .active_challenge_binding()
                .ok_or_else(|| "authentication_run_active_challenge_missing".to_string())?;
            if channel != AuthenticationChallengeChannel::SmsOtp || !delivery_triggered {
                return Err("authentication_run_active_challenge_invalid".to_string());
            }
            let status = im_receipts_watch_status(&record.run.binding, &watch.watch_id).await?;
            let status_watch = watch_from_response(&status)?;
            if status_watch.get("phase").and_then(Value::as_str) != Some("terminal") {
                return Err("authentication_run_sms_candidate_pending".to_string());
            }
            if status_watch.get("terminalReason").and_then(Value::as_str) != Some("candidate_found")
                || status_watch.get("candidateCount").and_then(Value::as_u64) != Some(1)
            {
                return Err("authentication_run_sms_candidate_not_unique".to_string());
            }
            let delivery_fence_sequence = status_watch
                .pointer("/cursors/deliveryFenceSequence")
                .and_then(Value::as_u64)
                .ok_or_else(|| "authentication_run_sms_delivery_fence_missing".to_string())?;
            let evidence = observe_page(daemon, &recipe).await?;
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            if classified.state != SiteLoginState::SmsOtpForm {
                return Err("authentication_run_sms_form_missing".to_string());
            }
            let selector = evidence
                .sms_otp_selector
                .ok_or_else(|| "authentication_run_sms_field_missing".to_string())?;
            require_browser_input(command, daemon)?;
            reserve_effect(
                &repository,
                command,
                &run_id,
                &operation_id,
                AuthenticationActionKind::SubmitSmsOtp,
                &classified.state_instance_id,
            )?;
            let outcome =
                match consume_im_receipts_code(&record, &watch.watch_id, delivery_fence_sequence)
                    .await
                {
                    Ok(code) => {
                        fill_and_submit(daemon, &selector, &code, &recipe.sms_otp.submit_labels)
                            .await
                    }
                    Err(error) => Err(error),
                };
            let action_result = outcome.map(|_| AuthenticationActionReceipt {
                provider_id: "im-receipts+agent-browser.bill-login-v1".to_string(),
                effect_id: effect_id(
                    &run_id,
                    &operation_id,
                    AuthenticationActionKind::SubmitSmsOtp,
                ),
                action: AuthenticationActionKind::SubmitSmsOtp,
                native_credential_store_used: false,
                credentials_replayed: false,
                challenge_material_consumed: true,
                response_only_material_consumption: true,
                delivery_watch_ready_before_trigger: true,
                delivery_fence_id: Some(watch.delivery_fence_id.clone()),
                candidate_count: Some(1),
                same_profile_new_tab: None,
            });
            complete_challenge_action(
                &repository,
                command,
                &run_id,
                &operation_id,
                &challenge_id,
                action_result,
            )
        }
        AuthenticationRunState::Verifying => {
            let evidence = observe_page(daemon, &recipe).await?;
            let classified = classify_site_page(
                &recipe,
                &record.run.binding.target_organization_ref,
                &evidence,
            )?;
            if classified.state != SiteLoginState::Authenticated
                || !classified.exact_organization_authenticated
            {
                return Err("authentication_run_verification_pending".to_string());
            }
            let receipt = Ok(AuthenticationVerifierReceipt {
                verifier_id: "agent-browser.bill-login-v1.company-route".to_string(),
                target_service_id: record.run.binding.target_service_id.clone(),
                target_account_ref: record.run.binding.target_account_ref.clone(),
                profile_id: record.run.binding.profile_id.clone(),
                browser_id: record.run.binding.browser_id.clone(),
                session_name: record.run.binding.session_name.clone(),
                exact_target_authenticated: true,
            });
            let (updated, transition_error) = repository.mutate(|state| {
                let current = state
                    .service_authentication_run(&run_id)
                    .ok_or_else(|| "authentication_run_not_found".to_string())?;
                caller_owns_run(command, current)?;
                let mut verifier = OneShotVerifier(receipt.clone());
                state
                    .verify_service_authentication_run(&run_id, &operation_id, &mut verifier)
                    .map_err(|error| error.cli_message("authentication_run_verify_failed"))
            })?;
            if let Some(error) = transition_error {
                return Err(format!("authentication_run_verify_failed:{error:?}"));
            }
            Ok(run_projection(&updated, false))
        }
        AuthenticationRunState::Authenticated
        | AuthenticationRunState::OperatorInterventionRequired
        | AuthenticationRunState::Blocked
        | AuthenticationRunState::Failed
        | AuthenticationRunState::Cancelled => Ok(run_projection(&record, true)),
        AuthenticationRunState::AwaitingPasswordManagerDecision => {
            Err("authentication_run_browser_chrome_provider_unavailable".to_string())
        }
    }
}

fn complete_site_action(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    command: &Value,
    run_id: &str,
    operation_id: &str,
    expected_action: AuthenticationActionKind,
    outcome: Result<SiteLoginActionReceipt, String>,
) -> Result<Value, String> {
    let adapter_outcome = outcome.map_err(|_| AuthenticationActionFailure::EffectUnproven);
    let (updated, completion) = repository.mutate(|state| {
        let current = state
            .service_authentication_run(run_id)
            .ok_or_else(|| "authentication_run_not_found".to_string())?;
        caller_owns_run(command, current)?;
        state
            .complete_service_authentication_site_action(
                run_id,
                operation_id,
                expected_action,
                adapter_outcome.clone(),
            )
            .map_err(|error| error.cli_message("authentication_run_site_action_failed"))
    })?;
    if let ServiceAuthenticationRunCompletion::TransitionFailed(error) = completion {
        return Err(format!("authentication_run_site_action_failed:{error:?}"));
    }
    Ok(run_projection(&updated, false))
}

fn complete_delivery_trigger_action(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    command: &Value,
    run_id: &str,
    operation_id: &str,
    challenge_id: &str,
    outcome: Result<AuthenticationActionReceipt, String>,
) -> Result<Value, String> {
    let adapter_outcome = outcome.map_err(|_| AuthenticationActionFailure::EffectUnproven);
    let (updated, completion) = repository.mutate(|state| {
        let current = state
            .service_authentication_run(run_id)
            .ok_or_else(|| "authentication_run_not_found".to_string())?;
        caller_owns_run(command, current)?;
        state
            .complete_service_authentication_delivery_action(
                run_id,
                operation_id,
                challenge_id,
                adapter_outcome.clone(),
            )
            .map_err(|error| error.cli_message("authentication_run_credential_action_failed"))
    })?;
    if let ServiceAuthenticationRunCompletion::TransitionFailed(error) = completion {
        return Err(format!(
            "authentication_run_credential_action_failed:{error:?}"
        ));
    }
    Ok(run_projection(&updated, false))
}

fn complete_challenge_action(
    repository: &LockedServiceStateRepository<JsonServiceStateStore>,
    command: &Value,
    run_id: &str,
    operation_id: &str,
    challenge_id: &str,
    outcome: Result<AuthenticationActionReceipt, String>,
) -> Result<Value, String> {
    let adapter_outcome = outcome.map_err(|_| AuthenticationActionFailure::EffectUnproven);
    let (updated, completion) = repository.mutate(|state| {
        let current = state
            .service_authentication_run(run_id)
            .ok_or_else(|| "authentication_run_not_found".to_string())?;
        caller_owns_run(command, current)?;
        state
            .complete_service_authentication_challenge_action(
                run_id,
                operation_id,
                challenge_id,
                adapter_outcome.clone(),
            )
            .map_err(|error| error.cli_message("authentication_run_challenge_action_failed"))
    })?;
    if let ServiceAuthenticationRunCompletion::TransitionFailed(error) = completion {
        return Err(format!(
            "authentication_run_challenge_action_failed:{error:?}"
        ));
    }
    Ok(run_projection(&updated, false))
}

pub(crate) async fn handle_service_authentication_run(
    command: &Value,
    daemon: &mut DaemonState,
) -> Result<Value, String> {
    let action = command
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "authentication_run_action_required".to_string())?;
    let repository = LockedServiceStateRepository::default_json()?;
    match action {
        "service_authentication_run_start" => {
            let intent = parse_start_intent(command)?;
            let mut snapshot = repository.load_snapshot()?;
            let (existing, replayed) =
                start_run_in_state(&mut snapshot, intent.clone(), "1970-01-01T00:00:00Z")?;
            if replayed {
                return Ok(journey_projection(&snapshot, &existing, true));
            }
            let origin = crate::connection::stable_time::authority_now()?.service_origin()?;
            origin
                .deadline_ms(intent.deadline_ms)
                .map_err(str::to_owned)?;
            let created_at = chrono::DateTime::from_timestamp_millis(origin.earliest_utc_ms as i64)
                .ok_or("authentication_run_created_at_invalid")?
                .to_rfc3339();
            repository.mutate(|state| {
                let (mut record, replayed) =
                    start_run_in_state(state, intent.clone(), &created_at)?;
                if !replayed {
                    record.deadline_origin = Some(origin.clone());
                    record.relative_deadline_ms = Some(intent.deadline_ms);
                    state
                        .authentication_runs
                        .insert(record.run.run_id.clone(), record.clone());
                }
                Ok(journey_projection(state, &record, replayed))
            })
        }
        "service_authentication_run_status" => {
            let run_id = required_string(command, "authenticationRunId")?;
            let state = repository.load_snapshot()?;
            let record = state
                .service_authentication_run(&run_id)
                .ok_or_else(|| "authentication_run_not_found".to_string())?;
            caller_owns_run(command, record)?;
            Ok(journey_projection(&state, record, false))
        }
        "service_authentication_run_cancel" => {
            let run_id = required_string(command, "authenticationRunId")?;
            let operation_id = required_string(command, "operationId")?;
            let record = repository.mutate(|state| {
                let record = state
                    .service_authentication_run(&run_id)
                    .ok_or_else(|| "authentication_run_not_found".to_string())?;
                caller_owns_run(command, record)?;
                state
                    .cancel_service_authentication_run(&run_id, &operation_id)
                    .map_err(|error| error.cli_message("authentication_run_cancel_failed"))
            })?;
            Ok(run_projection(&record, false))
        }
        "service_authentication_run_resume" => resume_authentication_run(command, daemon).await,
        "service_authentication_recipe_status" => {
            let recipe_id = required_string(command, "siteRecipeId")?;
            let target_service_id = required_string(command, "targetServiceId")?;
            let recipe = load_site_login_recipe(&recipe_id)?;
            if recipe.target_service_id != target_service_id {
                return Err("authentication_run_recipe_target_mismatch".to_string());
            }
            Ok(json!({
                "schemaVersion": recipe.schema_version,
                "siteRecipeId": recipe.recipe_id,
                "targetServiceId": recipe.target_service_id,
                "policyDigest": site_login_recipe_digest(&recipe_id)?,
            }))
        }
        _ => Err(format!("authentication_run_action_unsupported:{action}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::service_model::{
        BrowserHealth, BrowserProcess, BrowserSession, BrowserTab, ProfileOrigin,
        ServiceTabHandleTraceFilter, TabLifecycle,
    };
    use crate::native::service_profile_access_policy::{
        ProfileChildAccess, ProfileConnectionState, ProfileIdentityAssurance,
    };

    fn handle() -> ServiceTabHandle {
        ServiceTabHandle {
            browser_id: "browser-1".to_string(),
            session_name: Some("session-1".to_string()),
            tab_id: "tab-1".to_string(),
            target_id: Some("target-1".to_string()),
            profile_id: Some("profile-1".to_string()),
            profile_origin: ProfileOrigin::AgentBrowserOwned,
            lease_id: Some("session-1".to_string()),
            lease_state: Some(LeaseState::Exclusive),
            owner_session_id: Some("session-1".to_string()),
            profile_access: Some(ProfileChildAccess {
                schema_version: "agent-browser.profile-child-access.v1".to_string(),
                parent_policy_revision: 1,
                access_decision_id: "decision-1".to_string(),
                subject_id: Some("principal-1".to_string()),
                identity_assurance: ProfileIdentityAssurance::AuthenticatedIngress,
                connection_instance_id: Some("connection-1".to_string()),
                connection_state: ProfileConnectionState::Active,
                permissions: Vec::new(),
            }),
            trace_filter: ServiceTabHandleTraceFilter {
                browser_id: Some("browser-1".to_string()),
                profile_id: Some("profile-1".to_string()),
                session_id: Some("session-1".to_string()),
                service_name: Some("books-receipts".to_string()),
                agent_name: Some("closeout-worker".to_string()),
                task_name: Some("bill-auth".to_string()),
            },
            valid: true,
            ..ServiceTabHandle::default()
        }
    }

    fn service_state() -> ServiceState {
        let handle = handle();
        let mut state = ServiceState::default();
        state.browsers.insert(
            "browser-1".to_string(),
            BrowserProcess {
                id: "browser-1".to_string(),
                profile_id: Some("profile-1".to_string()),
                health: BrowserHealth::Ready,
                active_session_ids: vec!["session-1".to_string()],
                ..BrowserProcess::default()
            },
        );
        state.sessions.insert(
            "session-1".to_string(),
            BrowserSession {
                id: "session-1".to_string(),
                service_name: Some("books-receipts".to_string()),
                agent_name: Some("closeout-worker".to_string()),
                task_name: Some("bill-auth".to_string()),
                profile_id: Some("profile-1".to_string()),
                lease: LeaseState::Exclusive,
                ..BrowserSession::default()
            },
        );
        state.tabs.insert(
            "tab-1".to_string(),
            BrowserTab {
                id: "tab-1".to_string(),
                browser_id: "browser-1".to_string(),
                target_id: Some("target-1".to_string()),
                session_id: Some("session-1".to_string()),
                lifecycle: TabLifecycle::Ready,
                owner_session_id: Some("session-1".to_string()),
                profile_access: handle.profile_access,
                ..BrowserTab::default()
            },
        );
        state.site_policies.insert(
            "bill".to_string(),
            crate::native::service_model::SitePolicy {
                id: "bill".to_string(),
                name: "Bill".to_string(),
                origin_pattern: "https://bill.test".to_string(),
                ..crate::native::service_model::SitePolicy::default()
            },
        );
        state
    }

    fn start_command(state: &ServiceState) -> Value {
        let current = state.service_tab_handle("tab-1").unwrap();
        json!({
            "action": "service_authentication_run_start",
            "serviceName": "books-receipts",
            "agentName": "closeout-worker",
            "taskName": "bill-auth",
            "clientSubjectId": "principal-1",
            "targetServiceId": "bill",
            "accountRef": "opaque-account-1",
            "organizationRef": "opaque-organization-1",
            "challengeProviderId": "im-receipts",
            "challengeProviderTenantRef": "opaque-tenant-1",
            "challengeProviderAccountRef": "opaque-provider-account-1",
            "profileId": "profile-1",
            "browserId": "browser-1",
            "sessionName": "session-1",
            "siteRecipeId": "bill-login-v1",
            "policyDigest": site_login_recipe_digest("bill-login-v1").unwrap(),
            "idempotencyKey": "auth-idempotency-1",
            "deadlineMs": 120000,
            "maxTransitions": 32,
            "serviceTabHandle": current,
        })
    }

    #[tokio::test]
    async fn public_authentication_origin_preserves_legacy_reads_and_pending_fences() {
        use crate::connection::stable_time::{Fixture, Stamp};
        let home = std::env::temp_dir().join(format!("ab-auth-origin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let environment =
            crate::test_utils::EnvGuard::new(&["HOME", "AGENT_BROWSER_TEST_ALLOW_LIVE_HOME"]);
        environment.set("HOME", home.to_str().unwrap());
        environment.set("AGENT_BROWSER_TEST_ALLOW_LIVE_HOME", "1");
        let repository = LockedServiceStateRepository::default_json().unwrap();
        let state = service_state();
        let command = start_command(&state);
        repository
            .mutate(|retained| {
                *retained = state.clone();
                Ok(())
            })
            .unwrap();
        let stamp = Stamp {
            epoch: "11111111-1111-4111-8111-111111111111".into(),
            counter: 1,
            frequency_hz: 1000,
            earliest_utc_ns: 1767225600000000000,
            latest_utc_ns: 1767225600000000000,
        };
        let _time = Fixture::set(Ok(stamp.clone()));
        let mut daemon = DaemonState::new();
        let started = handle_service_authentication_run(&command, &mut daemon)
            .await
            .unwrap();
        let id = started["runId"].as_str().unwrap();
        assert_eq!(started["createdAt"], "2026-01-01T00:00:00+00:00");
        let mut resume = command.clone();
        resume["action"] = json!("service_authentication_run_resume");
        resume["authenticationRunId"] = json!(id);
        resume["operationId"] = json!("new-original-intent");
        let retained = repository.load_snapshot().unwrap().authentication_runs[id].clone();
        assert_eq!(retained.relative_deadline_ms, Some(120000));
        let deadline = retained
            .deadline_origin
            .as_ref()
            .unwrap()
            .deadline_ms(120000)
            .unwrap();
        let _overlap = Fixture::set(Ok(Stamp {
            counter: 2,
            earliest_utc_ns: (deadline as i64 - 1) * 1_000_000,
            latest_utc_ns: deadline as i64 * 1_000_000,
            ..stamp.clone()
        }));
        assert_eq!(
            handle_service_authentication_run(&resume, &mut daemon)
                .await
                .unwrap_err(),
            "authentication_run_deadline_time_uncertain"
        );
        let _expired = Fixture::set(Ok(Stamp {
            counter: 3,
            earliest_utc_ns: deadline as i64 * 1_000_000,
            latest_utc_ns: deadline as i64 * 1_000_000,
            ..stamp.clone()
        }));
        assert_eq!(
            handle_service_authentication_run(&resume, &mut daemon)
                .await
                .unwrap_err(),
            "authentication_run_deadline_expired"
        );
        let _outage = Fixture::set(Err("stable_time_client_start_failed".into()));
        assert_eq!(
            handle_service_authentication_run(&command, &mut daemon)
                .await
                .unwrap()["replayed"],
            true
        );
        repository
            .mutate(|state| {
                let record = state.authentication_runs.get_mut(id).unwrap();
                record.deadline_origin = None;
                record.relative_deadline_ms = None;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            handle_service_authentication_run(&resume, &mut daemon)
                .await
                .unwrap_err(),
            "authentication_run_deadline_origin_unqualified"
        );
        let mut status = resume.clone();
        status["action"] = json!("service_authentication_run_status");
        assert_eq!(
            handle_service_authentication_run(&status, &mut daemon)
                .await
                .unwrap()["runId"],
            id
        );
        // Retain an exact unresolved effect through the existing model seam.
        // No network/browser/provider call is made by reservation.
        repository
            .mutate(|state| {
                state
                    .reserve_service_authentication_effect(
                        id,
                        "pending-original",
                        AuthenticationActionKind::SubmitAccountIdentifier,
                        "page-original",
                        "2026-01-01T00:00:01Z",
                        "2026-01-01T00:00:01Z",
                    )
                    .map_err(|error| error.cli_message(""))?;
                Ok(())
            })
            .unwrap();
        let pending = repository.load_snapshot().unwrap().authentication_runs[id].clone();
        assert_eq!(
            handle_service_authentication_run(&resume, &mut daemon)
                .await
                .unwrap_err(),
            "authentication_run_effect_outcome_unknown"
        );
        assert_eq!(
            repository.load_snapshot().unwrap().authentication_runs[id],
            pending
        );
        let mut cancel = resume.clone();
        cancel["action"] = json!("service_authentication_run_cancel");
        cancel["operationId"] = json!("cancel-retained-intent");
        assert_eq!(
            handle_service_authentication_run(&cancel, &mut daemon)
                .await
                .unwrap()["state"],
            "cancelled"
        );
        assert!(
            project_service_authentication_run(
                &repository.load_snapshot().unwrap().authentication_runs[id],
                false
            )
            .effect_pending,
            "cancellation must not erase an unresolved original effect"
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[tokio::test]
    async fn verify_only_follower_observes_its_exact_background_tab_without_activating_it() {
        use crate::connection::stable_time::{Fixture, Stamp};
        use crate::native::browser::BrowserManager;
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;

        let (state, owner, follower) = journey_commands();
        let repository = LockedServiceStateRepository::default_json().unwrap();
        repository
            .mutate(|retained| {
                *retained = state.clone();
                Ok(())
            })
            .unwrap();
        let _time = Fixture::set(Ok(Stamp {
            epoch: "11111111-1111-4111-8111-111111111111".into(),
            counter: 1,
            frequency_hz: 1000,
            earliest_utc_ns: 1767225600000000000,
            latest_utc_ns: 1767225600000000000,
        }));
        let mut daemon = DaemonState::new();
        daemon.session_id = "session-2".into();
        let first = handle_service_authentication_run(&owner, &mut daemon)
            .await
            .unwrap();
        let second = handle_service_authentication_run(&follower, &mut daemon)
            .await
            .unwrap();
        let first_id = first["runId"].as_str().unwrap();
        repository
            .mutate(|state| {
                state
                    .authentication_runs
                    .get_mut(first_id)
                    .unwrap()
                    .run
                    .state = AuthenticationRunState::Authenticated;
                Ok(())
            })
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("ws://{}", listener.local_addr().unwrap());
        let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = messages.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(message))) = socket.next().await {
                let command: Value = serde_json::from_str(&message).unwrap();
                observed.lock().unwrap().push(command.clone());
                let result = match command["method"].as_str().unwrap() {
                    "Target.getTargets" => json!({"targetInfos": [
                        {"targetId": "target-1", "type": "page", "url": "about:blank", "title": ""},
                        {"targetId": "target-2", "type": "page", "url": "about:blank", "title": ""}
                    ]}),
                    "Target.attachToTarget" => json!({"sessionId": command["params"]["targetId"]}),
                    "Runtime.evaluate" => json!({"result": {"type": "object", "value": {
                        "url": "https://app.bill.com/companies/opaque-organization-1/",
                        "title": "Fixture",
                        "visibleButtonLabels": []
                    }}}),
                    _ => json!({}),
                };
                socket
                    .send(Message::Text(
                        json!({"id": command["id"], "result": result}).to_string(),
                    ))
                    .await
                    .unwrap();
            }
        });
        daemon.browser = Some(
            BrowserManager::connect_cdp_for_handoff(&endpoint, Some("target-1"))
                .await
                .unwrap(),
        );
        assert_eq!(
            daemon.browser.as_ref().unwrap().active_target_id().unwrap(),
            "target-1"
        );
        messages.lock().unwrap().clear();

        let resume = resume_command(follower, &second["runId"], "observe-original");
        let observed = handle_service_authentication_run(&resume, &mut daemon)
            .await
            .unwrap();
        assert_eq!(observed["state"], "verifying");
        let messages = messages.lock().unwrap();
        assert!(
            !messages.iter().any(|command| matches!(
                command["method"].as_str(),
                Some("Target.activateTarget" | "Page.bringToFront")
            )),
            "{messages:?}"
        );
        assert!(messages
            .iter()
            .any(|command| command["method"] == "Runtime.evaluate"
                && command["sessionId"] == "target-2"));
        server.abort();
    }

    #[tokio::test]
    async fn later_deadline_follower_retires_only_a_definitely_expired_inactive_owner() {
        use crate::connection::stable_time::{Fixture, Stamp};

        let start = Stamp {
            epoch: "11111111-1111-4111-8111-111111111111".into(),
            counter: 1,
            frequency_hz: 1000,
            earliest_utc_ns: 1767225600000000000,
            latest_utc_ns: 1767225600000000000,
        };
        let repository = LockedServiceStateRepository::default_json().unwrap();
        for scenario in [
            "inactive",
            "overlap",
            "pending",
            "legacy",
            "wrong_route",
            "stale_access",
            "expired_follower",
        ] {
            let (state, mut owner, follower) = journey_commands();
            owner["deadlineMs"] = json!(1_000);
            repository
                .mutate(|retained| {
                    let revision = retained.state_revision;
                    *retained = state.clone();
                    retained.state_revision = revision;
                    Ok(())
                })
                .unwrap();
            let _start_time = Fixture::set(Ok(start.clone()));
            let mut daemon = DaemonState::new();
            daemon.session_id = "session-2".into();
            let first = handle_service_authentication_run(&owner, &mut daemon)
                .await
                .unwrap();
            let second = handle_service_authentication_run(&follower, &mut daemon)
                .await
                .unwrap();
            let first_id = first["runId"].as_str().unwrap();
            assert_eq!(second["journeyRole"], "waiting");

            repository
                .mutate(|state| {
                    if scenario == "pending" {
                        state
                            .reserve_service_authentication_effect(
                                first_id,
                                "original-input",
                                AuthenticationActionKind::SubmitAccountIdentifier,
                                "original-page",
                                "2026-01-01T00:00:00Z",
                                "2026-01-01T00:00:00Z",
                            )
                            .map_err(|error| error.cli_message(""))?;
                    }
                    if scenario == "stale_access" {
                        state
                            .tabs
                            .get_mut("tab-2")
                            .unwrap()
                            .profile_access
                            .as_mut()
                            .unwrap()
                            .parent_policy_revision += 1;
                    }
                    if scenario == "legacy" {
                        let record = state.authentication_runs.get_mut(first_id).unwrap();
                        let mut saved = serde_json::to_value(&*record).unwrap();
                        saved.as_object_mut().unwrap().remove("ownerActivity");
                        *record = serde_json::from_value(saved).unwrap();
                    }
                    Ok(())
                })
                .unwrap();
            let before = repository.load_snapshot().unwrap().authentication_runs[first_id].clone();

            let elapsed = if scenario == "expired_follower" {
                120_000
            } else {
                1_000
            };
            let deadline = start.earliest_utc_ns + elapsed * 1_000_000;
            let _later_time = Fixture::set(Ok(Stamp {
                counter: 2,
                earliest_utc_ns: if scenario == "overlap" {
                    deadline - 1_000_000
                } else {
                    deadline
                },
                latest_utc_ns: deadline,
                ..start.clone()
            }));
            if scenario == "wrong_route" {
                daemon.session_id = "another-session".into();
            }
            let resume = resume_command(follower.clone(), &second["runId"], "continue");
            let result = handle_service_authentication_run(&resume, &mut daemon).await;
            if scenario == "inactive" {
                assert_eq!(
                    result,
                    Err("authentication_run_retained_browser_not_running".into())
                );
                let mut status = resume;
                status["action"] = json!("service_authentication_run_status");
                let reopened = handle_service_authentication_run(&status, &mut daemon)
                    .await
                    .unwrap();
                assert_eq!(reopened["journeyRole"], "owner");
                let old_resume = resume_command(owner, &first["runId"], "stale-owner");
                let former_owner = handle_service_authentication_run(&old_resume, &mut daemon)
                    .await
                    .unwrap();
                assert_eq!(former_owner["state"], "cancelled");
                assert!(repository
                    .mutate(|state| {
                        state
                            .reserve_service_authentication_effect(
                                first_id,
                                "stale-original-input",
                                AuthenticationActionKind::SubmitAccountIdentifier,
                                "original-page",
                                "2026-01-01T00:00:00Z",
                                "2026-01-01T00:00:00Z",
                            )
                            .map_err(|error| error.cli_message(""))
                    })
                    .is_err());
                continue;
            }
            match scenario {
                "wrong_route" => assert!(result
                    .unwrap_err()
                    .starts_with("service_tab_route_mismatch")),
                "pending" => assert_eq!(result.unwrap()["journeyRole"], "reconcile"),
                "stale_access" => assert_eq!(
                    result.unwrap_err(),
                    "authentication_run_service_tab_handle_changed"
                ),
                "expired_follower" => {
                    assert_eq!(result.unwrap_err(), "authentication_run_deadline_expired")
                }
                _ => assert_eq!(result.unwrap()["journeyRole"], "waiting"),
            }
            assert_eq!(
                repository.load_snapshot().unwrap().authentication_runs[first_id],
                before,
                "{scenario}"
            );
        }
    }

    fn journey_commands() -> (ServiceState, Value, Value) {
        let mut state = service_state();
        let browser_id = "session:session-2";
        let mut browser = state.browsers.remove("browser-1").unwrap();
        browser.id = browser_id.into();
        browser.active_session_ids.push("session-2".into());
        state.browsers.insert(browser.id.clone(), browser);
        state.tabs.get_mut("tab-1").unwrap().browser_id = browser_id.into();

        let mut session = state.sessions["session-1"].clone();
        session.id = "session-2".into();
        session.task_name = Some("peer-task".into());
        state.sessions.insert(session.id.clone(), session);
        let mut tab = state.tabs["tab-1"].clone();
        tab.id = "tab-2".into();
        tab.target_id = Some("target-2".into());
        tab.session_id = Some("session-2".into());
        tab.owner_session_id = Some("session-2".into());
        state.tabs.insert(tab.id.clone(), tab);

        let mut owner = start_command(&state);
        owner["browserId"] = json!(browser_id);
        let mut follower = owner.clone();
        follower["idempotencyKey"] = json!("peer-key");
        follower["taskName"] = json!("peer-task");
        follower["sessionName"] = json!("session-2");
        follower["serviceTabHandle"] = json!(state.service_tab_handle("tab-2").unwrap());
        (state, owner, follower)
    }

    fn resume_command(mut command: Value, run_id: &Value, operation_id: &str) -> Value {
        command["action"] = json!("service_authentication_run_resume");
        command["authenticationRunId"] = run_id.clone();
        command["operationId"] = json!(operation_id);
        command
    }

    #[test]
    fn separate_task_handles_share_progress_without_sharing_caller_authority() {
        let (mut state, first, peer) = journey_commands();
        let (owner, _) = start_run_in_state(
            &mut state,
            parse_start_intent(&first).unwrap(),
            "2026-09-10T12:00:00Z",
        )
        .unwrap();
        let (joined, _) = start_run_in_state(
            &mut state,
            parse_start_intent(&peer).unwrap(),
            "2026-09-10T12:00:01Z",
        )
        .unwrap();
        assert!(caller_owns_run(&peer, &owner).is_err());
        assert!(caller_owns_run(&peer, &joined).is_ok());
        let status = journey_projection(&state, &joined, false);
        assert_eq!(status["journeyRole"], "waiting");
        assert_eq!(
            status["journeyId"],
            run_projection(&owner, false)["journeyId"]
        );
        assert!(!status.to_string().contains(&owner.run.run_id));
    }

    #[test]
    fn start_is_exact_handle_bound_idempotent_and_secret_free() {
        let mut state = service_state();
        let command = start_command(&state);
        let intent = parse_start_intent(&command).unwrap();
        let (first, replayed) =
            start_run_in_state(&mut state, intent, "2026-09-10T12:00:00Z").unwrap();
        assert!(!replayed);
        let replay_intent = parse_start_intent(&command).unwrap();
        let (second, replayed) =
            start_run_in_state(&mut state, replay_intent, "2026-09-10T12:01:00Z").unwrap();
        assert!(replayed);
        assert_eq!(first, second);
        assert_eq!(state.authentication_runs.len(), 1);
        let projection = run_projection(&first, false).to_string();
        assert!(!projection.contains("opaque-account-1"));
        assert!(!projection.contains("auth-idempotency-1"));

        let encoded = serde_json::to_value(&state).unwrap();
        let decoded: ServiceState = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.authentication_runs, state.authentication_runs);
    }

    #[test]
    fn challenge_admission_is_retained_separately_from_authentication_failure() {
        let mut state = service_state();
        let challenge_task_id =
            crate::native::service_challenge_task::complete_provider_free_test_task(
                &mut state,
                "books-receipts",
                "closeout-worker",
                "bill-auth",
                "principal-1",
                "bill",
                "authentication-run-start",
                "pass_after_acknowledged_resolution",
            )
            .unwrap();
        let mut command = start_command(&state);
        command["challengeTaskId"] = json!(challenge_task_id);
        command["sitePolicyId"] = json!("bill");

        let (mut record, replayed) = start_run_in_state(
            &mut state,
            parse_start_intent(&command).unwrap(),
            "2026-09-16T00:02:00Z",
        )
        .unwrap();
        assert!(!replayed);
        assert_eq!(
            record
                .challenge_consumer_admission
                .as_ref()
                .unwrap()
                .consumer_admission,
            agent_browser_challenge_control::ChallengeConsumerAdmission::Admitted
        );

        record.run.state = AuthenticationRunState::Failed;
        let projection = run_projection(&record, false);
        assert_eq!(projection["state"], "failed");
        assert_eq!(
            projection["challengeConsumerAdmission"]["consumerAdmission"],
            "admitted"
        );
        assert_eq!(
            projection["challengeConsumerAdmission"]["challengeOutcome"],
            "passed"
        );
    }

    #[test]
    fn persisted_challenge_admission_rejects_an_untyped_shape() {
        let mut state = service_state();
        let challenge_task_id =
            crate::native::service_challenge_task::complete_provider_free_test_task(
                &mut state,
                "books-receipts",
                "closeout-worker",
                "bill-auth",
                "principal-1",
                "bill",
                "authentication-run-start",
                "challenge_not_present",
            )
            .unwrap();
        let mut command = start_command(&state);
        command["challengeTaskId"] = json!(challenge_task_id);
        command["sitePolicyId"] = json!("bill");
        let (record, _) = start_run_in_state(
            &mut state,
            parse_start_intent(&command).unwrap(),
            "2026-09-16T00:02:00Z",
        )
        .unwrap();
        let mut persisted = serde_json::to_value(record).unwrap();
        persisted["challengeConsumerAdmission"] = json!({
            "consumerAdmission": "admitted"
        });

        assert!(serde_json::from_value::<ServiceAuthenticationRunRecord>(persisted).is_err());
    }

    #[test]
    fn partial_challenge_admission_binding_is_rejected() {
        let state = service_state();
        let mut command = start_command(&state);
        command["challengeTaskId"] = json!("challenge-task-1");
        assert_eq!(
            parse_start_intent(&command).unwrap_err(),
            "authentication_run_challenge_admission_incomplete"
        );
    }

    #[test]
    fn shared_task_lease_is_accepted_but_released_lease_is_rejected() {
        let mut shared = service_state();
        shared.sessions.get_mut("session-1").unwrap().lease = LeaseState::Shared;
        let shared_command = start_command(&shared);
        start_run_in_state(
            &mut shared,
            parse_start_intent(&shared_command).unwrap(),
            "2026-09-10T12:00:00Z",
        )
        .unwrap();

        let mut released = service_state();
        released.sessions.get_mut("session-1").unwrap().lease = LeaseState::Released;
        let released_command = start_command(&released);
        assert_eq!(
            start_run_in_state(
                &mut released,
                parse_start_intent(&released_command).unwrap(),
                "2026-09-10T12:00:00Z",
            )
            .unwrap_err(),
            "authentication_run_service_tab_handle_mismatch:supplied_valid"
        );
    }

    #[test]
    fn idempotency_key_reuse_with_changed_request_is_rejected() {
        let mut state = service_state();
        let command = start_command(&state);
        start_run_in_state(
            &mut state,
            parse_start_intent(&command).unwrap(),
            "2026-09-10T12:00:00Z",
        )
        .unwrap();

        let mut changed = command;
        changed["deadlineMs"] = json!(121000);
        assert_eq!(
            start_run_in_state(
                &mut state,
                parse_start_intent(&changed).unwrap(),
                "2026-09-10T12:01:00Z",
            )
            .unwrap_err(),
            "authentication_run_idempotency_conflict"
        );
        assert_eq!(state.authentication_runs.len(), 1);
    }

    #[test]
    fn wrong_principal_or_stale_handle_fails_before_record_creation() {
        let mut state = service_state();
        let mut wrong_principal = start_command(&state);
        wrong_principal["clientSubjectId"] = json!("different-principal");
        assert_eq!(
            start_run_in_state(
                &mut state,
                parse_start_intent(&wrong_principal).unwrap(),
                "2026-09-10T12:00:00Z",
            )
            .unwrap_err(),
            "authentication_run_service_tab_handle_mismatch:principal_id"
        );
        let mut stale = start_command(&state);
        stale["serviceTabHandle"]["valid"] = json!(false);
        assert_eq!(
            start_run_in_state(
                &mut state,
                parse_start_intent(&stale).unwrap(),
                "2026-09-10T12:00:00Z",
            )
            .unwrap_err(),
            "authentication_run_service_tab_handle_mismatch:supplied_valid"
        );
        assert!(state.authentication_runs.is_empty());
    }

    #[test]
    fn forbidden_secret_and_generic_input_fields_are_rejected() {
        let state = service_state();
        for field in ["username", "password", "otp", "uiAction", "selector"] {
            let mut command = start_command(&state);
            command[field] = json!("synthetic-secret-canary");
            assert_eq!(
                parse_start_intent(&command).unwrap_err(),
                format!("authentication_run_forbidden_field:{field}")
            );
        }
    }

    #[test]
    fn vault_marker_selects_closed_browser_autofill_without_changing_vault_behavior() {
        let recipe = load_site_login_recipe("bill-login-v1").unwrap();
        assert_eq!(
            password_submission_source(&recipe, BROWSER_AUTOFILL_VAULT_MARKER),
            PasswordSubmissionSource::BrowserAutofill
        );
        assert_eq!(
            password_submission_source(&recipe, ""),
            PasswordSubmissionSource::Vault
        );
        assert_eq!(
            password_submission_source(&recipe, "nonempty-vault-secret"),
            PasswordSubmissionSource::Vault
        );
        assert_eq!(
            PasswordSubmissionSource::BrowserAutofill.provider_id(),
            "agent-browser.bill-login-v1.browser-autofill+vault-identifier+im-receipts"
        );
        assert_eq!(
            PasswordSubmissionSource::Vault.provider_id(),
            "agent-browser.bill-login-v1.vault+im-receipts"
        );
    }
}
