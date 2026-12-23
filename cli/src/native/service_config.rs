//! Persistent service configuration mutations.
//!
//! These helpers keep HTTP and MCP mutation surfaces aligned while preserving
//! the JSON-backed service state as the current durable store.

use serde::Deserialize;
use serde_json::Value;

use super::service_model::{
    profile_seeding_handoff_id, BrowserCapabilityRegistry, BrowserProfile, BrowserSession,
    MonitorState, ProfileAllocationPolicy, ProfileKeyringPolicy, ProfileReadinessState,
    ProfileSeedingHandoffRecord, ProfileSeedingHandoffState, ProfileSeedingMode,
    ProfileTargetReadiness, ServiceActor, ServiceEntitySource, ServiceProvider, ServiceState,
    SiteMonitor, SitePolicy,
};
use super::service_profile_access_policy::{
    effective_profile_permissions, mutate_profile_policy, ProfileAccessPolicyState,
    ProfileEvictionMode, ProfileIdentityAssurance, ProfilePolicyMutationRequest,
    ProfilePolicyMutationResult, ProfilePolicyTarget, ServiceProfileAccessPolicy,
};
use super::service_store::{LockedServiceStateRepository, ServiceStateRepository};

fn validate_entity_id(id: &str, label: &str) -> Result<(), String> {
    if id.trim().is_empty() {
        return Err(format!("{label} id must not be empty"));
    }
    if id.contains('/') {
        return Err(format!("{label} id must not contain '/'"));
    }
    Ok(())
}

fn object_body_with_path_id(mut value: Value, id: &str, label: &str) -> Result<Value, String> {
    validate_entity_id(id, label)?;
    let Some(object) = value.as_object_mut() else {
        return Err(format!("{label} body must be a JSON object"));
    };
    if let Some(body_id) = object
        .get("id")
        .and_then(|value| value.as_str())
        .filter(|body_id| !body_id.is_empty())
    {
        if body_id != id {
            return Err(format!(
                "{label} body id '{body_id}' does not match path id '{id}'"
            ));
        }
    }
    object.insert("id".to_string(), Value::String(id.to_string()));
    Ok(value)
}

fn registry_collection_mut<'a>(
    registry: &'a mut BrowserCapabilityRegistry,
    collection: &str,
) -> Result<&'a mut Vec<Value>, String> {
    match collection {
        "browserHosts" => Ok(&mut registry.browser_hosts),
        "browserExecutables" => Ok(&mut registry.browser_executables),
        "browserCapabilities" => Ok(&mut registry.browser_capabilities),
        "profileCompatibility" => Ok(&mut registry.profile_compatibility),
        "browserPreferenceBindings" => Ok(&mut registry.browser_preference_bindings),
        "validationEvidence" => Ok(&mut registry.validation_evidence),
        _ => Err(format!(
            "Unknown browser capability registry collection: {collection}"
        )),
    }
}

fn registry_collection_label(collection: &str) -> Result<&'static str, String> {
    match collection {
        "browserHosts" => Ok("browser host"),
        "browserExecutables" => Ok("browser executable"),
        "browserCapabilities" => Ok("browser capability"),
        "profileCompatibility" => Ok("profile compatibility"),
        "browserPreferenceBindings" => Ok("browser preference binding"),
        "validationEvidence" => Ok("browser validation evidence"),
        _ => Err(format!(
            "Unknown browser capability registry collection: {collection}"
        )),
    }
}

fn browser_capability_registry_counts(registry: &BrowserCapabilityRegistry) -> Value {
    serde_json::json!({
        "browserHosts": registry.browser_hosts.len(),
        "browserExecutables": registry.browser_executables.len(),
        "browserCapabilities": registry.browser_capabilities.len(),
        "profileCompatibility": registry.profile_compatibility.len(),
        "browserPreferenceBindings": registry.browser_preference_bindings.len(),
        "validationEvidence": registry.validation_evidence.len(),
    })
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn validate_profile_policy(profile: &BrowserProfile) -> Result<(), String> {
    if profile.allocation == ProfileAllocationPolicy::CallerSupplied
        && non_empty(profile.user_data_dir.as_deref()).is_none()
    {
        return Err("caller_supplied profile allocation requires userDataDir".to_string());
    }
    if profile.allocation == ProfileAllocationPolicy::PerService
        && profile.shared_service_ids.len() > 1
    {
        return Err(
            "per_service profile allocation may list at most one sharedServiceIds entry"
                .to_string(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileFreshnessUpdate {
    pub login_id: Option<String>,
    pub site_id: Option<String>,
    pub target_service_id: Option<String>,
    pub target_service_ids: Vec<String>,
    pub account_id: Option<String>,
    pub account_ids: Vec<String>,
    #[serde(default = "default_freshness_readiness_state")]
    pub readiness_state: ProfileReadinessState,
    pub readiness_evidence: Option<String>,
    pub readiness_recommended_action: Option<String>,
    pub last_verified_at: Option<String>,
    pub freshness_expires_at: Option<String>,
    pub update_authenticated_service_ids: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileSeedingHandoffUpdate {
    pub target_service_id: Option<String>,
    pub state: Option<ProfileSeedingHandoffState>,
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    pub expires_at: Option<String>,
    pub last_prompted_at: Option<String>,
    pub declared_complete_at: Option<String>,
    pub closed_at: Option<String>,
    pub actor: Option<String>,
    pub note: Option<String>,
}

fn default_freshness_readiness_state() -> ProfileReadinessState {
    ProfileReadinessState::Fresh
}

impl ProfileFreshnessUpdate {
    fn target_ids(&self) -> Vec<String> {
        let mut targets = self.target_service_ids.clone();
        if let Some(target) = self
            .login_id
            .as_deref()
            .or(self.site_id.as_deref())
            .or(self.target_service_id.as_deref())
        {
            targets.push(target.to_string());
        }
        unique_non_empty_strings(targets)
    }

    fn login_id_for_row(&self) -> Option<String> {
        self.login_id
            .clone()
            .or_else(|| self.site_id.clone())
            .or_else(|| self.target_service_id.clone())
    }

    fn should_update_authenticated_service_ids(&self) -> bool {
        self.update_authenticated_service_ids.unwrap_or(true)
    }
}

fn unique_non_empty_strings(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn readiness_recommended_action(state: ProfileReadinessState) -> &'static str {
    match state {
        ProfileReadinessState::Fresh => "use_profile",
        ProfileReadinessState::Stale => "probe_target_auth_or_reseed_if_needed",
        ProfileReadinessState::BlockedByAttachedDevtools => {
            "close_attached_devtools_then_verify_profile"
        }
        ProfileReadinessState::NeedsManualSeeding => {
            "launch_detached_runtime_login_complete_signin_close_then_relaunch_attachable"
        }
        ProfileReadinessState::SeededUnknownFreshness => "probe_target_auth_or_reuse_if_acceptable",
        ProfileReadinessState::Unknown => "verify_or_seed_profile_before_authenticated_work",
    }
}

fn profile_seeding_setup_scopes(target_service_id: &str) -> Vec<String> {
    let normalized = target_service_id.to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "google" | "gmail" | "google-login" | "google_signin" | "google-signin"
    ) {
        vec![
            "signin".to_string(),
            "chrome_sync".to_string(),
            "passkeys".to_string(),
            "browser_plugins".to_string(),
        ]
    } else {
        vec!["signin".to_string()]
    }
}

fn readiness_evidence(state: ProfileReadinessState) -> &'static str {
    match state {
        ProfileReadinessState::Fresh => "client_reported_authenticated",
        ProfileReadinessState::Stale => "client_reported_stale",
        ProfileReadinessState::BlockedByAttachedDevtools => "client_reported_attached_devtools",
        ProfileReadinessState::NeedsManualSeeding => "client_reported_manual_seeding_needed",
        ProfileReadinessState::SeededUnknownFreshness => "client_reported_seeded_unknown_freshness",
        ProfileReadinessState::Unknown => "client_reported_unknown",
    }
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn rfc3339_minutes_from_now(minutes: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::minutes(minutes)).to_rfc3339()
}

fn normalize_session_owner(session: &mut BrowserSession) {
    if session.owner.is_system() {
        session.owner = ServiceActor::from_caller_context(
            session.service_name.as_deref(),
            session.agent_name.as_deref(),
        );
    }
}

fn validate_session_profile_policy(
    state: &ServiceState,
    session: &BrowserSession,
) -> Result<(), String> {
    let Some(profile_id) = non_empty(session.profile_id.as_deref()) else {
        return Ok(());
    };
    let Some(profile) = state.profiles.get(profile_id) else {
        return Err(format!(
            "session profileId '{profile_id}' does not match a persisted profile"
        ));
    };
    validate_profile_policy(profile)?;

    match profile.allocation {
        ProfileAllocationPolicy::SharedService | ProfileAllocationPolicy::PerService => {
            let Some(service_name) = non_empty(session.service_name.as_deref()) else {
                return Err(format!(
                    "session serviceName is required when using profile '{profile_id}' with {} allocation",
                    serde_json::to_string(&profile.allocation)
                        .unwrap_or_else(|_| "\"unknown\"".to_string())
                        .trim_matches('"')
                ));
            };
            if !profile.shared_service_ids.is_empty()
                && !profile
                    .shared_service_ids
                    .iter()
                    .any(|allowed| allowed == service_name)
            {
                return Err(format!(
                    "session serviceName '{service_name}' is not allowed to use profile '{profile_id}'"
                ));
            }
        }
        ProfileAllocationPolicy::PerSite
        | ProfileAllocationPolicy::PerIdentity
        | ProfileAllocationPolicy::CallerSupplied => {}
    }

    Ok(())
}

/// Upsert one service site-policy record into persisted service state.
pub fn upsert_site_policy(
    state: &mut ServiceState,
    id: &str,
    body: Value,
) -> Result<SitePolicy, String> {
    let body = object_body_with_path_id(body, id, "site policy")?;
    let policy = serde_json::from_value::<SitePolicy>(body)
        .map_err(|err| format!("Invalid site policy: {err}"))?;
    state.site_policies.insert(id.to_string(), policy.clone());
    state
        .entity_sources
        .site_policies
        .insert(id.to_string(), ServiceEntitySource::PersistedState);
    Ok(policy)
}

/// Delete one service site-policy record from persisted service state.
pub fn delete_site_policy(
    state: &mut ServiceState,
    id: &str,
) -> Result<Option<SitePolicy>, String> {
    validate_entity_id(id, "site policy")?;
    state.entity_sources.site_policies.remove(id);
    Ok(state.site_policies.remove(id))
}

/// Upsert one service profile record into persisted service state.
pub fn upsert_profile(
    state: &mut ServiceState,
    id: &str,
    body: Value,
) -> Result<BrowserProfile, String> {
    let body = object_body_with_path_id(body, id, "profile")?;
    let profile = serde_json::from_value::<BrowserProfile>(body)
        .map_err(|err| format!("Invalid profile: {err}"))?;
    validate_profile_policy(&profile)?;
    state.profiles.insert(id.to_string(), profile.clone());
    state
        .entity_sources
        .profiles
        .insert(id.to_string(), ServiceEntitySource::PersistedState);
    Ok(profile)
}

/// Join supported named runtime creation to the existing managed-profile catalog.
/// Existing policy, readiness and authentication metadata are preserved. A different
/// physical directory is a concrete configuration conflict, not a revision ceremony.
pub fn register_runtime_profile(id: &str, user_data_dir: &str) -> Result<BrowserProfile, String> {
    agent_browser_lease_authority::validate_runtime_profile_name(id)?;
    let requested = std::fs::canonicalize(user_data_dir)
        .map_err(|err| format!("runtime_profile_directory_unavailable: {err}"))?;
    let snapshot = super::service_store::load_default_service_state_snapshot()?;
    let observed_path = snapshot
        .profiles
        .get(id)
        .and_then(|profile| profile.user_data_dir.clone());
    if let Some(existing) = observed_path.as_deref() {
        let existing = std::fs::canonicalize(existing)
            .map_err(|err| format!("runtime_profile_directory_unavailable: {err}"))?;
        if existing != requested {
            return Err(format!(
                "runtime_profile_directory_conflict: profile {id} already names another directory"
            ));
        }
    }
    // All filesystem observation precedes this replayable pure state transform.
    // Re-read metadata on each replay so concurrent policy/readiness edits survive.
    super::service_store::mutate_default_service_state(|state| {
        let mut profile = state
            .profiles
            .get(id)
            .cloned()
            .unwrap_or_else(|| BrowserProfile {
                id: id.to_string(),
                name: id.to_string(),
                persistent: true,
                ..BrowserProfile::default()
            });
        if profile
            .user_data_dir
            .as_deref()
            .is_some_and(|path| path != user_data_dir && Some(path) != observed_path.as_deref())
        {
            return Err(format!("runtime_profile_directory_conflict: profile {id} changed directory during registration"));
        }
        profile.user_data_dir = Some(user_data_dir.to_string());
        validate_profile_policy(&profile)?;
        state.profiles.insert(id.to_string(), profile.clone());
        state
            .entity_sources
            .profiles
            .insert(id.to_string(), ServiceEntitySource::PersistedState);
        Ok(profile)
    })
}

/// Merge target-readiness freshness evidence into one persisted profile record.
pub fn update_profile_freshness(
    state: &mut ServiceState,
    id: &str,
    update: ProfileFreshnessUpdate,
) -> Result<BrowserProfile, String> {
    validate_entity_id(id, "profile")
        .map_err(|error| format!("profile_freshness_invalid:{error}"))?;
    let targets = update.target_ids();
    if targets.is_empty() {
        return Err(
            "profile_freshness_invalid:profile freshness update requires loginId, siteId, targetServiceId, or targetServiceIds"
                .to_string(),
        );
    }
    let login_id = update.login_id_for_row();
    let last_verified_at = update.last_verified_at.clone().unwrap_or_else(now_rfc3339);
    let updated_profile = {
        let Some(profile) = state.profiles.get_mut(id) else {
            return Err(format!(
                "profile_freshness_invalid:profile '{id}' does not exist"
            ));
        };

        for target in &targets {
            if !profile
                .target_service_ids
                .iter()
                .any(|existing| existing == target)
            {
                profile.target_service_ids.push(target.clone());
            }
            let manual_seeding_required =
                update.readiness_state == ProfileReadinessState::NeedsManualSeeding;
            let row = ProfileTargetReadiness {
                target_service_id: target.clone(),
                login_id: login_id.clone(),
                state: update.readiness_state,
                manual_seeding_required,
                evidence: update
                    .readiness_evidence
                    .clone()
                    .unwrap_or_else(|| readiness_evidence(update.readiness_state).to_string()),
                recommended_action: update.readiness_recommended_action.clone().unwrap_or_else(
                    || readiness_recommended_action(update.readiness_state).to_string(),
                ),
                seeding_mode: if manual_seeding_required {
                    ProfileSeedingMode::DetachedHeadedNoCdp
                } else {
                    ProfileSeedingMode::NotRequired
                },
                cdp_attachment_allowed_during_seeding: false,
                preferred_keyring: manual_seeding_required
                    .then_some(ProfileKeyringPolicy::BasicPasswordStore),
                setup_scopes: if manual_seeding_required {
                    profile_seeding_setup_scopes(target)
                } else {
                    Vec::new()
                },
                last_verified_at: Some(last_verified_at.clone()),
                freshness_expires_at: update.freshness_expires_at.clone(),
            };
            if let Some(existing) = profile
                .target_readiness
                .iter_mut()
                .find(|row| row.target_service_id == *target)
            {
                *existing = row;
            } else {
                profile.target_readiness.push(row);
            }
        }

        for account_id in unique_non_empty_strings(
            update
                .account_ids
                .iter()
                .cloned()
                .chain(update.account_id.iter().cloned())
                .collect(),
        ) {
            if !profile
                .account_ids
                .iter()
                .any(|existing| existing == &account_id)
            {
                profile.account_ids.push(account_id);
            }
        }

        if update.should_update_authenticated_service_ids() {
            for target in &targets {
                if matches!(
                    update.readiness_state,
                    ProfileReadinessState::Fresh | ProfileReadinessState::SeededUnknownFreshness
                ) {
                    if !profile
                        .authenticated_service_ids
                        .iter()
                        .any(|existing| existing == target)
                    {
                        profile.authenticated_service_ids.push(target.clone());
                    }
                } else {
                    profile
                        .authenticated_service_ids
                        .retain(|existing| existing != target);
                }
            }
        }

        // Allocation and access policy are unchanged by readiness evidence.
        // Revalidating legacy policy here contradicts existing profile selection.
        profile.clone()
    };

    advance_profile_seeding_handoffs_after_freshness(state, id, &targets, update.readiness_state);
    state
        .entity_sources
        .profiles
        .insert(id.to_string(), ServiceEntitySource::PersistedState);
    Ok(updated_profile)
}

fn advance_profile_seeding_handoffs_after_freshness(
    state: &mut ServiceState,
    profile_id: &str,
    target_service_ids: &[String],
    readiness_state: ProfileReadinessState,
) -> usize {
    let next_state = match readiness_state {
        ProfileReadinessState::Fresh | ProfileReadinessState::SeededUnknownFreshness => {
            ProfileSeedingHandoffState::Fresh
        }
        _ => ProfileSeedingHandoffState::VerificationPending,
    };
    let mut updated = 0;
    let updated_at = now_rfc3339();
    for target_service_id in target_service_ids {
        let handoff_id = profile_seeding_handoff_id(profile_id, target_service_id);
        let Some(record) = state.profile_seeding_handoffs.get_mut(&handoff_id) else {
            continue;
        };
        if !matches!(
            record.state,
            ProfileSeedingHandoffState::SeedingClosedUnverified
                | ProfileSeedingHandoffState::VerificationPending
        ) {
            continue;
        }
        if record.state == next_state {
            continue;
        }
        record.state = next_state;
        record.updated_at = Some(updated_at.clone());
        updated += 1;
    }
    updated
}

fn inferred_target_service_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "accounts.google.com" || host == "myaccount.google.com" {
        return Some("google".to_string());
    }
    if host == "mail.google.com" {
        return Some("gmail".to_string());
    }
    if host == "login.microsoftonline.com"
        || host == "login.live.com"
        || host == "account.microsoft.com"
    {
        return Some("microsoft".to_string());
    }
    None
}

/// Choose the target identity a detached runtime-login launch is seeding.
pub fn infer_profile_seeding_handoff_target(
    state: &ServiceState,
    profile_id: &str,
    url: Option<&str>,
) -> Option<String> {
    let profile = state.profiles.get(profile_id)?;
    let url_target = url.and_then(inferred_target_service_from_url);
    if let Some(url_target) = url_target.as_deref() {
        if profile
            .target_readiness
            .iter()
            .any(|row| row.target_service_id == url_target)
        {
            return Some(url_target.to_string());
        }
    }

    let mut manual_targets = profile
        .target_readiness
        .iter()
        .filter(|row| row.state == ProfileReadinessState::NeedsManualSeeding)
        .map(|row| row.target_service_id.clone())
        .collect::<Vec<_>>();
    manual_targets.sort();
    manual_targets.dedup();

    if manual_targets.len() == 1 {
        return manual_targets.into_iter().next();
    }
    url_target
}

/// Upsert one persisted CDP-free profile seeding handoff lifecycle record.
pub fn update_profile_seeding_handoff(
    state: &mut ServiceState,
    profile_id: &str,
    update: ProfileSeedingHandoffUpdate,
) -> Result<ProfileSeedingHandoffRecord, String> {
    validate_entity_id(profile_id, "profile")?;
    if !state.profiles.contains_key(profile_id) {
        return Err(format!("profile '{profile_id}' does not exist"));
    }
    let target_service_id = update
        .target_service_id
        .as_deref()
        .and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then_some(trimmed.to_string())
        })
        .ok_or_else(|| "profile seeding handoff update requires targetServiceId".to_string())?;
    let id = profile_seeding_handoff_id(profile_id, &target_service_id);
    let updated_at = now_rfc3339();
    let record = state
        .profile_seeding_handoffs
        .entry(id.clone())
        .or_insert_with(|| ProfileSeedingHandoffRecord {
            id: id.clone(),
            profile_id: profile_id.to_string(),
            target_service_id: target_service_id.clone(),
            ..ProfileSeedingHandoffRecord::default()
        });
    record.profile_id = profile_id.to_string();
    record.target_service_id = target_service_id;
    if let Some(lifecycle_state) = update.state {
        record.state = lifecycle_state;
    }
    if update.pid.is_some() {
        record.pid = update.pid;
    }
    if update.started_at.is_some() {
        record.started_at = update.started_at;
    }
    if update.expires_at.is_some() {
        record.expires_at = update.expires_at;
    }
    if update.last_prompted_at.is_some() {
        record.last_prompted_at = update.last_prompted_at;
    }
    if update.declared_complete_at.is_some() {
        record.declared_complete_at = update.declared_complete_at;
    }
    if update.closed_at.is_some() {
        record.closed_at = update.closed_at;
    }
    if update.actor.is_some() {
        record.actor = update.actor;
    }
    if update.note.is_some() {
        record.note = update.note;
    }
    record.updated_at = Some(updated_at);
    Ok(record.clone())
}

/// Record that agent-browser launched the CDP-free browser for manual seeding.
pub fn record_profile_seeding_handoff_launch(
    state: &mut ServiceState,
    profile_id: &str,
    target_service_id: &str,
    pid: u32,
    actor: Option<String>,
    note: Option<String>,
) -> Result<ProfileSeedingHandoffRecord, String> {
    update_profile_seeding_handoff(
        state,
        profile_id,
        ProfileSeedingHandoffUpdate {
            target_service_id: Some(target_service_id.to_string()),
            state: Some(ProfileSeedingHandoffState::SeedingWaitingForClose),
            pid: Some(pid),
            started_at: Some(now_rfc3339()),
            expires_at: Some(rfc3339_minutes_from_now(30)),
            last_prompted_at: Some(now_rfc3339()),
            actor,
            note,
            ..ProfileSeedingHandoffUpdate::default()
        },
    )
}

/// Advance persisted handoffs whose detached browser PID has exited.
pub fn refresh_profile_seeding_handoff_lifecycles(state: &mut ServiceState) -> usize {
    let mut updated = 0;
    for record in state.profile_seeding_handoffs.values_mut() {
        if !record.state.blocks_profile_lease() {
            continue;
        }
        let Some(pid) = record.pid else {
            continue;
        };
        if crate::runtime_profile::runtime_process_assessment(Some(&record.profile_id), pid)
            .preserves_evidence()
        {
            continue;
        }
        let now = now_rfc3339();
        record.state = ProfileSeedingHandoffState::SeedingClosedUnverified;
        if record.closed_at.is_none() {
            record.closed_at = Some(now.clone());
        }
        record.updated_at = Some(now);
        updated += 1;
    }
    updated
}

/// Delete one service profile record from persisted service state.
pub fn delete_profile(
    state: &mut ServiceState,
    id: &str,
) -> Result<Option<BrowserProfile>, String> {
    validate_entity_id(id, "profile")?;
    state.entity_sources.profiles.remove(id);
    Ok(state.profiles.remove(id))
}

/// Upsert one service session record into persisted service state.
pub fn upsert_session(
    state: &mut ServiceState,
    id: &str,
    body: Value,
) -> Result<BrowserSession, String> {
    let body = object_body_with_path_id(body, id, "session")?;
    let mut session = serde_json::from_value::<BrowserSession>(body)
        .map_err(|err| format!("Invalid session: {err}"))?;
    normalize_session_owner(&mut session);
    validate_session_profile_policy(state, &session)?;
    state.sessions.insert(id.to_string(), session.clone());
    Ok(session)
}

/// Delete one service session record from persisted service state.
pub fn delete_session(
    state: &mut ServiceState,
    id: &str,
) -> Result<Option<BrowserSession>, String> {
    validate_entity_id(id, "session")?;
    Ok(state.sessions.remove(id))
}

/// Upsert one service provider record into persisted service state.
pub fn upsert_provider(
    state: &mut ServiceState,
    id: &str,
    body: Value,
) -> Result<ServiceProvider, String> {
    let body = object_body_with_path_id(body, id, "provider")?;
    let provider = serde_json::from_value::<ServiceProvider>(body)
        .map_err(|err| format!("Invalid provider: {err}"))?;
    state.providers.insert(id.to_string(), provider.clone());
    Ok(provider)
}

/// Upsert one service monitor record into persisted service state.
pub fn upsert_monitor(
    state: &mut ServiceState,
    id: &str,
    body: Value,
) -> Result<SiteMonitor, String> {
    let body = object_body_with_path_id(body, id, "monitor")?;
    let monitor = serde_json::from_value::<SiteMonitor>(body)
        .map_err(|err| format!("Invalid monitor: {err}"))?;
    state.monitors.insert(id.to_string(), monitor.clone());
    Ok(monitor)
}

/// Upsert one advisory browser capability registry record into persisted service state.
pub fn upsert_browser_capability_registry_record(
    state: &mut ServiceState,
    collection: &str,
    id: &str,
    body: Value,
) -> Result<(Value, BrowserCapabilityRegistry, Value), String> {
    let label = registry_collection_label(collection)?;
    let mut body = object_body_with_path_id(body, id, label)?;
    if matches!(
        collection,
        "browserExecutables" | "browserPreferenceBindings"
    ) {
        agent_browser_service_model::normalize_browser_build_record(&mut body);
    }
    let collection_records =
        registry_collection_mut(&mut state.browser_capability_registry, collection)?;
    if let Some(existing) = collection_records.iter_mut().find(|record| {
        record
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|record_id| record_id == id)
    }) {
        *existing = body.clone();
    } else {
        collection_records.push(body.clone());
    }
    state.browser_capability_registry.generated_at = Some(now_rfc3339());
    let registry = state.browser_capability_registry.clone();
    let counts = browser_capability_registry_counts(&registry);
    Ok((body, registry, counts))
}

/// Delete one service monitor record from persisted service state.
pub fn delete_monitor(state: &mut ServiceState, id: &str) -> Result<Option<SiteMonitor>, String> {
    validate_entity_id(id, "monitor")?;
    Ok(state.monitors.remove(id))
}

/// Update one service monitor's execution state while retaining health history.
pub fn update_monitor_state(
    state: &mut ServiceState,
    id: &str,
    monitor_state: MonitorState,
) -> Result<SiteMonitor, String> {
    validate_entity_id(id, "monitor")?;
    let monitor = state
        .monitors
        .get_mut(id)
        .ok_or_else(|| format!("Unknown monitor id: {id}"))?;
    monitor.state = monitor_state;
    Ok(monitor.clone())
}

/// Clear reviewed monitor failure counts while preserving last failure evidence.
pub fn reset_monitor_failures(state: &mut ServiceState, id: &str) -> Result<SiteMonitor, String> {
    validate_entity_id(id, "monitor")?;
    let monitor = state
        .monitors
        .get_mut(id)
        .ok_or_else(|| format!("Unknown monitor id: {id}"))?;
    monitor.consecutive_failures = 0;
    if monitor.state == MonitorState::Faulted {
        monitor.state = MonitorState::Active;
    }
    Ok(monitor.clone())
}

/// Delete one service provider record from persisted service state.
pub fn delete_provider(
    state: &mut ServiceState,
    id: &str,
) -> Result<Option<ServiceProvider>, String> {
    validate_entity_id(id, "provider")?;
    Ok(state.providers.remove(id))
}

/// Upsert one persisted profile record under the serialized state mutator.
pub fn upsert_persisted_profile(id: &str, body: Value) -> Result<BrowserProfile, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_profile_in_repository(&repository, id, body)
}

/// Update one persisted profile's freshness rows under the serialized state mutator.
pub fn update_persisted_profile_freshness(id: &str, body: Value) -> Result<BrowserProfile, String> {
    let update = serde_json::from_value::<ProfileFreshnessUpdate>(body).map_err(|err| {
        format!("profile_freshness_invalid:Invalid profile freshness update: {err}")
    })?;
    let repository = LockedServiceStateRepository::default_json()?;
    update_profile_freshness_in_repository(&repository, id, update)
}

/// Update one persisted profile seeding handoff under the serialized state mutator.
pub fn update_persisted_profile_seeding_handoff(
    id: &str,
    body: Value,
) -> Result<ProfileSeedingHandoffRecord, String> {
    let update = serde_json::from_value::<ProfileSeedingHandoffUpdate>(body)
        .map_err(|err| format!("Invalid profile seeding handoff update: {err}"))?;
    let repository = LockedServiceStateRepository::default_json()?;
    update_profile_seeding_handoff_in_repository(&repository, id, update)
}

/// Record a default persisted CDP-free runtime-login launch, if it maps to a known profile target.
pub fn record_persisted_profile_seeding_handoff_launch(
    profile_id: &str,
    url: Option<&str>,
    pid: u32,
) -> Result<Option<ProfileSeedingHandoffRecord>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    repository.mutate(|state| {
        state.refresh_profile_readiness();
        let Some(target_service_id) = infer_profile_seeding_handoff_target(state, profile_id, url)
        else {
            return Ok(None);
        };
        record_profile_seeding_handoff_launch(
            state,
            profile_id,
            &target_service_id,
            pid,
            Some("agent-browser".to_string()),
            Some("detached runtime login launched without CDP".to_string()),
        )
        .map(Some)
    })
}

/// Delete one persisted profile record under the serialized state mutator.
pub fn delete_persisted_profile(id: &str) -> Result<Option<BrowserProfile>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    delete_profile_in_repository(&repository, id)
}

/// Upsert one persisted session record under the serialized state mutator.
pub fn upsert_persisted_session(id: &str, body: Value) -> Result<BrowserSession, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_session_in_repository(&repository, id, body)
}

/// Delete one persisted session record under the serialized state mutator.
pub fn delete_persisted_session(id: &str) -> Result<Option<BrowserSession>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    delete_session_in_repository(&repository, id)
}

/// Upsert one persisted site-policy record under the serialized state mutator.
pub fn upsert_persisted_site_policy(id: &str, body: Value) -> Result<SitePolicy, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_site_policy_in_repository(&repository, id, body)
}

/// Delete one persisted site-policy record under the serialized state mutator.
pub fn delete_persisted_site_policy(id: &str) -> Result<Option<SitePolicy>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    delete_site_policy_in_repository(&repository, id)
}

/// Upsert one persisted provider record under the serialized state mutator.
pub fn upsert_persisted_provider(id: &str, body: Value) -> Result<ServiceProvider, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_provider_in_repository(&repository, id, body)
}

/// Delete one persisted provider record under the serialized state mutator.
pub fn delete_persisted_provider(id: &str) -> Result<Option<ServiceProvider>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    delete_provider_in_repository(&repository, id)
}

/// Upsert one persisted monitor record under the serialized state mutator.
pub fn upsert_persisted_monitor(id: &str, body: Value) -> Result<SiteMonitor, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_monitor_in_repository(&repository, id, body)
}

/// Upsert one persisted advisory browser capability registry record.
pub fn upsert_persisted_browser_capability_registry_record(
    collection: &str,
    id: &str,
    body: Value,
) -> Result<(Value, BrowserCapabilityRegistry, Value), String> {
    let repository = LockedServiceStateRepository::default_json()?;
    upsert_browser_capability_registry_record_in_repository(&repository, collection, id, body)
}

/// Delete one persisted monitor record under the serialized state mutator.
pub fn delete_persisted_monitor(id: &str) -> Result<Option<SiteMonitor>, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    delete_monitor_in_repository(&repository, id)
}

/// Update one persisted monitor's execution state under the serialized mutator.
pub fn update_persisted_monitor_state(
    id: &str,
    monitor_state: MonitorState,
) -> Result<SiteMonitor, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    update_monitor_state_in_repository(&repository, id, monitor_state)
}

/// Clear one persisted monitor's reviewed failure count under the serialized mutator.
pub fn reset_persisted_monitor_failures(id: &str) -> Result<SiteMonitor, String> {
    let repository = LockedServiceStateRepository::default_json()?;
    reset_monitor_failures_in_repository(&repository, id)
}

pub fn upsert_profile_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    body: Value,
) -> Result<BrowserProfile, String> {
    repository.mutate(|state| upsert_profile(state, id, body.clone()))
}

pub fn update_profile_freshness_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    update: ProfileFreshnessUpdate,
) -> Result<BrowserProfile, String> {
    repository.mutate(|state| update_profile_freshness(state, id, update.clone()))
}

pub fn update_profile_seeding_handoff_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    update: ProfileSeedingHandoffUpdate,
) -> Result<ProfileSeedingHandoffRecord, String> {
    repository.mutate(|state| update_profile_seeding_handoff(state, id, update.clone()))
}

pub fn delete_profile_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<Option<BrowserProfile>, String> {
    repository.mutate(|state| delete_profile(state, id))
}

pub(crate) struct ProfilePolicyMutationInput<'a> {
    pub(crate) profile_id: &'a str,
    pub(crate) expected_revision: u64,
    pub(crate) target: ProfilePolicyTarget,
    pub(crate) subject_id: Option<&'a str>,
    pub(crate) assurance: ProfileIdentityAssurance,
    pub(crate) eviction_mode: Option<ProfileEvictionMode>,
    pub(crate) grace_deadline: Option<String>,
    pub(crate) now: &'a str,
}

pub(crate) fn mutate_profile_policy_in_repository(
    repository: &impl ServiceStateRepository,
    input: ProfilePolicyMutationInput<'_>,
) -> Result<ProfilePolicyMutationResult, String> {
    repository.mutate(|state| {
        let current = state
            .profiles
            .get(input.profile_id)
            .ok_or_else(|| format!("Profile '{}' was not found", input.profile_id))?
            .access_policy
            .clone()
            .unwrap_or_else(|| ServiceProfileAccessPolicy::shared_local_default(input.profile_id));
        let prospective = ServiceProfileAccessPolicy {
            profile_id: input.profile_id.to_string(),
            mode: input.target.mode,
            state: ProfileAccessPolicyState::Active,
            default_permissions: input.target.default_permissions.clone(),
            grants: input.target.grants.clone(),
            ..current.clone()
        };
        let incompatible_occupancy = state
            .tabs
            .values()
            // A successful release retains child ACL history on the closed row.
            // Disconnection alone is not terminal and must still fence narrowing.
            .filter(|tab| tab.lifecycle != super::service_model::TabLifecycle::Closed)
            .filter(|tab| service_tab_uses_profile(state, tab, input.profile_id))
            .filter_map(|tab| {
                let child = tab.profile_access.as_ref()?;
                let allowed = effective_profile_permissions(
                    &prospective,
                    child.subject_id.as_deref(),
                    child.identity_assurance,
                );
                child
                    .permissions
                    .iter()
                    .any(|permission| !allowed.contains(permission))
                    .then(|| tab.id.clone())
            })
            .collect::<Vec<_>>();
        let result = mutate_profile_policy(
            &current,
            ProfilePolicyMutationRequest {
                expected_revision: input.expected_revision,
                target: input.target.clone(),
                subject_id: input.subject_id,
                assurance: input.assurance,
                incompatible_occupancy,
                eviction_mode: input.eviction_mode,
                grace_deadline: input.grace_deadline.clone(),
                now: input.now,
            },
        )
        .map_err(|failure| {
            serde_json::to_string(&failure)
                .unwrap_or_else(|_| "profile_policy_mutation_failed".to_string())
        })?;
        if let Some(plan) = result.eviction_plan.as_ref() {
            super::service_profile_lifecycle::register_profile_eviction_authorization(
                &mut state.profile_lifecycle_authorizations,
                plan,
                input.assurance,
                input.now,
            )?;
        }
        let profile = state
            .profiles
            .get_mut(input.profile_id)
            .expect("profile existence was checked before mutation");
        profile.access_policy = Some(result.policy.clone());
        Ok(result)
    })
}

fn service_tab_uses_profile(
    state: &ServiceState,
    tab: &super::service_model::BrowserTab,
    profile_id: &str,
) -> bool {
    tab.owner_session_id
        .as_deref()
        .or(tab.session_id.as_deref())
        .and_then(|session_id| state.sessions.get(session_id))
        .and_then(|session| session.profile_id.as_deref())
        .or_else(|| {
            state
                .browsers
                .get(&tab.browser_id)
                .and_then(|browser| browser.profile_id.as_deref())
        })
        == Some(profile_id)
}

pub fn upsert_session_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    body: Value,
) -> Result<BrowserSession, String> {
    repository.mutate(|state| upsert_session(state, id, body.clone()))
}

pub fn delete_session_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<Option<BrowserSession>, String> {
    repository.mutate(|state| delete_session(state, id))
}

pub fn upsert_site_policy_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    body: Value,
) -> Result<SitePolicy, String> {
    repository.mutate(|state| upsert_site_policy(state, id, body.clone()))
}

pub fn delete_site_policy_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<Option<SitePolicy>, String> {
    repository.mutate(|state| delete_site_policy(state, id))
}

pub fn upsert_provider_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    body: Value,
) -> Result<ServiceProvider, String> {
    repository.mutate(|state| upsert_provider(state, id, body.clone()))
}

pub fn delete_provider_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<Option<ServiceProvider>, String> {
    repository.mutate(|state| delete_provider(state, id))
}

pub fn upsert_monitor_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    body: Value,
) -> Result<SiteMonitor, String> {
    repository.mutate(|state| upsert_monitor(state, id, body.clone()))
}

pub fn upsert_browser_capability_registry_record_in_repository(
    repository: &impl ServiceStateRepository,
    collection: &str,
    id: &str,
    body: Value,
) -> Result<(Value, BrowserCapabilityRegistry, Value), String> {
    repository.mutate(|state| {
        upsert_browser_capability_registry_record(state, collection, id, body.clone())
    })
}

pub fn delete_monitor_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<Option<SiteMonitor>, String> {
    repository.mutate(|state| delete_monitor(state, id))
}

pub fn update_monitor_state_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
    monitor_state: MonitorState,
) -> Result<SiteMonitor, String> {
    repository.mutate(|state| update_monitor_state(state, id, monitor_state))
}

pub fn reset_monitor_failures_in_repository(
    repository: &impl ServiceStateRepository,
    id: &str,
) -> Result<SiteMonitor, String> {
    repository.mutate(|state| reset_monitor_failures(state, id))
}

#[cfg(test)]
mod tests {
    use super::super::service_store::{JsonServiceStateStore, ServiceStateStore};
    use super::*;
    use crate::test_utils::EnvGuard;
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_state_path(label: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "agent-browser-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("state.json")
    }

    #[test]
    fn upsert_site_policy_sets_path_id_and_defaults() {
        let mut state = ServiceState::default();

        let policy = upsert_site_policy(
            &mut state,
            "google",
            json!({
                "originPattern": "https://accounts.google.com",
                "interactionMode": "human_like_input"
            }),
        )
        .unwrap();

        assert_eq!(policy.id, "google");
        assert_eq!(policy.origin_pattern, "https://accounts.google.com");
        assert!(state.site_policies.contains_key("google"));
    }

    #[test]
    fn upsert_profile_sets_path_id_and_defaults() {
        let mut state = ServiceState::default();

        let profile = upsert_profile(
            &mut state,
            "journal-downloader",
            json!({
                "name": "Journal Downloader",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true
            }),
        )
        .unwrap();

        assert_eq!(profile.id, "journal-downloader");
        assert_eq!(profile.name, "Journal Downloader");
        assert!(profile.persistent);
        assert!(state.profiles.contains_key("journal-downloader"));
    }

    #[test]
    fn upsert_profile_rejects_caller_supplied_without_user_data_dir() {
        let mut state = ServiceState::default();

        let err = upsert_profile(
            &mut state,
            "custom-profile",
            json!({
                "name": "Custom",
                "allocation": "caller_supplied"
            }),
        )
        .unwrap_err();

        assert!(err.contains("requires userDataDir"));
    }

    #[test]
    fn upsert_browser_capability_registry_record_sets_path_id_and_counts() {
        let mut state = ServiceState::default();

        let (record, registry, counts) = upsert_browser_capability_registry_record(
            &mut state,
            "browserExecutables",
            "stealth-current",
            json!({
                "hostId": "local-linux",
                "buildLabel": "chromiumQ"
            }),
        )
        .unwrap();

        assert_eq!(record["id"], "stealth-current");
        assert_eq!(registry.browser_executables[0]["id"], "stealth-current");
        assert_eq!(counts["browserExecutables"], 1);
        assert!(registry.generated_at.is_some());
    }

    #[test]
    fn upsert_browser_capability_registry_record_rejects_conflicting_body_id() {
        let mut state = ServiceState::default();

        let err = upsert_browser_capability_registry_record(
            &mut state,
            "browserHosts",
            "local-linux",
            json!({"id": "other-host"}),
        )
        .unwrap_err();

        assert!(err.contains("does not match path id"));
    }

    #[test]
    fn update_profile_freshness_merges_readiness_and_auth_targets() {
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "journal-google",
            json!({
                "name": "Journal Google",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true,
                "targetServiceIds": ["google"],
                "authenticatedServiceIds": ["google"],
                "sharedServiceIds": ["JournalDownloader"],
                "targetReadiness": [{
                    "targetServiceId": "google",
                    "loginId": "google",
                    "state": "fresh",
                    "manualSeedingRequired": false,
                    "evidence": "auth_probe_cookie_present",
                    "recommendedAction": "use_profile",
                    "lastVerifiedAt": "2026-05-06T12:00:00Z",
                    "freshnessExpiresAt": "2026-05-06T13:00:00Z"
                }]
            }),
        )
        .unwrap();

        let profile = update_profile_freshness(
            &mut state,
            "journal-google",
            serde_json::from_value(json!({
                "loginId": "google",
                "readinessState": "stale",
                "readinessEvidence": "auth_probe_cookie_missing",
                "lastVerifiedAt": "2026-05-06T14:00:00Z"
            }))
            .unwrap(),
        )
        .unwrap();

        assert_eq!(profile.authenticated_service_ids, Vec::<String>::new());
        assert_eq!(profile.target_readiness.len(), 1);
        assert_eq!(
            profile.target_readiness[0].state,
            ProfileReadinessState::Stale
        );
        assert_eq!(
            profile.target_readiness[0].evidence,
            "auth_probe_cookie_missing"
        );
        assert_eq!(
            profile.target_readiness[0].last_verified_at.as_deref(),
            Some("2026-05-06T14:00:00Z")
        );
    }

    #[test]
    fn profile_seeding_handoff_launch_records_waiting_and_refreshes_closed_pid() {
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "google-work",
            json!({
                "name": "Google Work",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true,
                "targetServiceIds": ["google"],
                "targetReadiness": [{
                    "targetServiceId": "google",
                    "loginId": "google",
                    "state": "needs_manual_seeding",
                    "manualSeedingRequired": true
                }]
            }),
        )
        .unwrap();

        let target = infer_profile_seeding_handoff_target(
            &state,
            "google-work",
            Some("https://accounts.google.com"),
        );
        assert_eq!(target.as_deref(), Some("google"));

        let record = record_profile_seeding_handoff_launch(
            &mut state,
            "google-work",
            "google",
            99_999_999,
            Some("agent-browser".to_string()),
            Some("detached runtime login launched without CDP".to_string()),
        )
        .unwrap();
        assert_eq!(
            record.state,
            ProfileSeedingHandoffState::SeedingWaitingForClose
        );
        assert_eq!(record.pid, Some(99_999_999));
        assert!(record.started_at.is_some());
        assert!(record.expires_at.is_some());

        assert_eq!(refresh_profile_seeding_handoff_lifecycles(&mut state), 1);
        let refreshed = &state.profile_seeding_handoffs["google-work:google"];
        assert_eq!(
            refreshed.state,
            ProfileSeedingHandoffState::SeedingClosedUnverified
        );
        assert!(refreshed.closed_at.is_some());
    }

    #[test]
    fn profile_seeding_handoff_treats_live_unrelated_pid_as_closed() {
        let guard = EnvGuard::new(&["HOME"]);
        let home = unique_state_path("seeding-pid-reuse-home")
            .parent()
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(&home).unwrap();
        guard.set("HOME", home.to_str().unwrap());
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "reused-pid-profile",
            json!({
                "name": "Reused PID Profile",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true,
                "targetServiceIds": ["example"]
            }),
        )
        .unwrap();
        record_profile_seeding_handoff_launch(
            &mut state,
            "reused-pid-profile",
            "example",
            std::process::id(),
            None,
            None,
        )
        .unwrap();

        assert_eq!(refresh_profile_seeding_handoff_lifecycles(&mut state), 1);
        assert_eq!(
            state.profile_seeding_handoffs["reused-pid-profile:example"].state,
            ProfileSeedingHandoffState::SeedingClosedUnverified
        );
        assert!(crate::process_identity::process_exists(std::process::id()));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn profile_freshness_update_advances_closed_seeding_handoff() {
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "google-work",
            json!({
                "name": "Google Work",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true,
                "targetServiceIds": ["google"],
                "targetReadiness": [{
                    "targetServiceId": "google",
                    "loginId": "google",
                    "state": "needs_manual_seeding",
                    "manualSeedingRequired": true
                }]
            }),
        )
        .unwrap();
        state.profile_seeding_handoffs.insert(
            "google-work:google".to_string(),
            ProfileSeedingHandoffRecord {
                id: "google-work:google".to_string(),
                profile_id: "google-work".to_string(),
                target_service_id: "google".to_string(),
                state: ProfileSeedingHandoffState::SeedingClosedUnverified,
                closed_at: Some("2026-05-10T12:00:00Z".to_string()),
                ..ProfileSeedingHandoffRecord::default()
            },
        );

        update_profile_freshness(
            &mut state,
            "google-work",
            serde_json::from_value(json!({
                "loginId": "google",
                "readinessState": "stale",
                "readinessEvidence": "post_seeding_auth_probe_missing_cookie",
                "lastVerifiedAt": "2026-05-10T12:05:00Z"
            }))
            .unwrap(),
        )
        .unwrap();

        assert_eq!(
            state.profile_seeding_handoffs["google-work:google"].state,
            ProfileSeedingHandoffState::VerificationPending
        );

        update_profile_freshness(
            &mut state,
            "google-work",
            serde_json::from_value(json!({
                "loginId": "google",
                "readinessState": "fresh",
                "readinessEvidence": "post_seeding_auth_probe_cookie_present",
                "lastVerifiedAt": "2026-05-10T12:10:00Z"
            }))
            .unwrap(),
        )
        .unwrap();

        assert_eq!(
            state.profile_seeding_handoffs["google-work:google"].state,
            ProfileSeedingHandoffState::Fresh
        );
        assert_eq!(
            state.profiles["google-work"].authenticated_service_ids,
            vec!["google".to_string()]
        );
    }

    #[test]
    fn upsert_session_rejects_body_id_mismatch() {
        let mut state = ServiceState::default();

        let err = upsert_session(
            &mut state,
            "journal-run",
            json!({
                "id": "other",
                "serviceName": "JournalDownloader"
            }),
        )
        .unwrap_err();

        assert!(err.contains("does not match path id"));
    }

    #[test]
    fn upsert_session_infers_owner_from_agent_label() {
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "journal-downloader",
            json!({
                "name": "Journal Downloader",
                "allocation": "per_service",
                "sharedServiceIds": ["JournalDownloader"]
            }),
        )
        .unwrap();

        let session = upsert_session(
            &mut state,
            "journal-run",
            json!({
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "profileId": "journal-downloader",
                "lease": "exclusive"
            }),
        )
        .unwrap();

        assert_eq!(session.owner, ServiceActor::Agent("codex".to_string()));
    }

    #[test]
    fn upsert_session_rejects_unknown_profile() {
        let mut state = ServiceState::default();

        let err = upsert_session(
            &mut state,
            "journal-run",
            json!({
                "serviceName": "JournalDownloader",
                "profileId": "missing-profile"
            }),
        )
        .unwrap_err();

        assert!(err.contains("does not match a persisted profile"));
    }

    #[test]
    fn upsert_session_rejects_service_not_allowed_by_profile() {
        let mut state = ServiceState::default();
        upsert_profile(
            &mut state,
            "journal-downloader",
            json!({
                "name": "Journal Downloader",
                "allocation": "per_service",
                "sharedServiceIds": ["JournalDownloader"]
            }),
        )
        .unwrap();

        let err = upsert_session(
            &mut state,
            "other-run",
            json!({
                "serviceName": "OtherService",
                "profileId": "journal-downloader"
            }),
        )
        .unwrap_err();

        assert!(err.contains("is not allowed to use profile"));
    }

    #[test]
    fn upsert_provider_rejects_body_id_mismatch() {
        let mut state = ServiceState::default();

        let err = upsert_provider(
            &mut state,
            "manual",
            json!({
                "id": "other",
                "kind": "manual_approval"
            }),
        )
        .unwrap_err();

        assert!(err.contains("does not match path id"));
    }

    #[test]
    fn delete_provider_reports_removed_record() {
        let mut state = ServiceState::default();
        upsert_provider(
            &mut state,
            "manual",
            json!({
                "displayName": "Dashboard approval",
                "kind": "manual_approval"
            }),
        )
        .unwrap();

        let removed = delete_provider(&mut state, "manual").unwrap();

        assert!(removed.is_some());
        assert!(!state.providers.contains_key("manual"));
    }

    #[test]
    fn upsert_monitor_sets_path_id_and_defaults() {
        let mut state = ServiceState::default();

        let monitor = upsert_monitor(
            &mut state,
            "google-login-freshness",
            json!({
                "name": "Google login freshness",
                "target": {"site_policy": "google"},
                "intervalMs": 60000,
                "state": "paused"
            }),
        )
        .unwrap();

        assert_eq!(monitor.id, "google-login-freshness");
        assert_eq!(monitor.name, "Google login freshness");
        assert!(state.monitors.contains_key("google-login-freshness"));
    }

    #[test]
    fn delete_monitor_reports_removed_record() {
        let mut state = ServiceState::default();
        upsert_monitor(
            &mut state,
            "google-login-freshness",
            json!({
                "name": "Google login freshness",
                "target": {"site_policy": "google"},
                "intervalMs": 60000,
                "state": "paused"
            }),
        )
        .unwrap();

        let removed = delete_monitor(&mut state, "google-login-freshness").unwrap();

        assert!(removed.is_some());
        assert!(!state.monitors.contains_key("google-login-freshness"));
    }

    #[test]
    fn update_monitor_state_preserves_health_history() {
        let mut state = ServiceState::default();
        upsert_monitor(
            &mut state,
            "google-login-freshness",
            json!({
                "name": "Google login freshness",
                "target": {"site_policy": "google"},
                "intervalMs": 60000,
                "state": "faulted",
                "lastFailedAt": "2026-05-07T00:00:00Z",
                "lastResult": "login_stale",
                "consecutiveFailures": 3
            }),
        )
        .unwrap();

        let monitor =
            update_monitor_state(&mut state, "google-login-freshness", MonitorState::Paused)
                .unwrap();

        assert_eq!(monitor.state, MonitorState::Paused);
        assert_eq!(
            monitor.last_failed_at.as_deref(),
            Some("2026-05-07T00:00:00Z")
        );
        assert_eq!(monitor.consecutive_failures, 3);
    }

    #[test]
    fn update_monitor_state_rejects_unknown_monitor() {
        let mut state = ServiceState::default();

        let err = update_monitor_state(&mut state, "missing", MonitorState::Active).unwrap_err();

        assert!(err.contains("Unknown monitor id"));
    }

    #[test]
    fn reset_monitor_failures_clears_counter_and_preserves_evidence() {
        let mut state = ServiceState::default();
        upsert_monitor(
            &mut state,
            "google-login-freshness",
            json!({
                "name": "Google login freshness",
                "target": {"site_policy": "google"},
                "intervalMs": 60000,
                "state": "faulted",
                "lastFailedAt": "2026-05-07T00:00:00Z",
                "lastResult": "login_stale",
                "consecutiveFailures": 3
            }),
        )
        .unwrap();

        let monitor = reset_monitor_failures(&mut state, "google-login-freshness").unwrap();

        assert_eq!(monitor.state, MonitorState::Active);
        assert_eq!(monitor.consecutive_failures, 0);
        assert_eq!(
            monitor.last_failed_at.as_deref(),
            Some("2026-05-07T00:00:00Z")
        );
        assert_eq!(monitor.last_result.as_deref(), Some("login_stale"));
    }

    #[test]
    fn repository_helpers_mutate_explicit_repository() {
        let path = unique_state_path("service-config-repository");
        let store = JsonServiceStateStore::new(&path);
        let repository = LockedServiceStateRepository::new(store.clone());

        let profile = upsert_profile_in_repository(
            &repository,
            "journal-downloader",
            json!({
                "name": "Journal Downloader",
                "allocation": "per_service",
                "keyring": "basic_password_store",
                "persistent": true
            }),
        )
        .unwrap();
        let session = upsert_session_in_repository(
            &repository,
            "journal-run",
            json!({
                "serviceName": "JournalDownloader",
                "agentName": "codex",
                "taskName": "probeACSwebsite",
                "profileId": "journal-downloader",
                "lease": "exclusive",
                "cleanup": "close_browser"
            }),
        )
        .unwrap();
        let policy = upsert_site_policy_in_repository(
            &repository,
            "google",
            json!({
                "originPattern": "https://accounts.google.com",
                "interactionMode": "human_like_input"
            }),
        )
        .unwrap();
        let provider = upsert_provider_in_repository(
            &repository,
            "manual",
            json!({
                "displayName": "Dashboard approval",
                "kind": "manual_approval"
            }),
        )
        .unwrap();
        let monitor = upsert_monitor_in_repository(
            &repository,
            "google-login-freshness",
            json!({
                "name": "Google login freshness",
                "target": {"site_policy": "google"},
                "intervalMs": 60000,
                "state": "paused"
            }),
        )
        .unwrap();
        let resumed_monitor = update_monitor_state_in_repository(
            &repository,
            "google-login-freshness",
            MonitorState::Active,
        )
        .unwrap();
        let reset_monitor =
            reset_monitor_failures_in_repository(&repository, "google-login-freshness").unwrap();
        let removed_session = delete_session_in_repository(&repository, "journal-run").unwrap();
        let removed = delete_provider_in_repository(&repository, "manual").unwrap();
        let removed_monitor =
            delete_monitor_in_repository(&repository, "google-login-freshness").unwrap();

        let persisted = store.load().unwrap();
        assert_eq!(profile.id, "journal-downloader");
        assert_eq!(session.id, "journal-run");
        assert_eq!(policy.id, "google");
        assert_eq!(provider.id, "manual");
        assert_eq!(monitor.id, "google-login-freshness");
        assert_eq!(resumed_monitor.state, MonitorState::Active);
        assert_eq!(reset_monitor.consecutive_failures, 0);
        assert!(removed_session.is_some());
        assert!(persisted.profiles.contains_key("journal-downloader"));
        assert!(!persisted.sessions.contains_key("journal-run"));
        assert!(removed.is_some());
        assert!(removed_monitor.is_some());
        assert!(persisted.site_policies.contains_key("google"));
        assert!(!persisted.providers.contains_key("manual"));
        assert!(!persisted.monitors.contains_key("google-login-freshness"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn profile_policy_repository_mutation_persists_drain_and_lifecycle_authorization() {
        use crate::native::service_model::{BrowserProcess, BrowserTab};
        use crate::native::service_profile_access_policy::{
            ProfileAccessGrant, ProfileAccessMode, ProfileChildAccess, ProfileConnectionState,
            ProfilePermission,
        };

        let path = unique_state_path("profile-policy-drain");
        let store = JsonServiceStateStore::new(&path);
        let repository = LockedServiceStateRepository::new(store.clone());
        let admin_grant = ProfileAccessGrant {
            subject_id: "principal:admin".to_string(),
            minimum_assurance: ProfileIdentityAssurance::RegisteredCapability,
            permissions: vec![
                ProfilePermission::PolicyWrite,
                ProfilePermission::Drain,
                ProfilePermission::Evict,
            ],
        };
        let policy = ServiceProfileAccessPolicy {
            profile_id: "research-gov".to_string(),
            revision: 7,
            grants: vec![admin_grant.clone()],
            ..ServiceProfileAccessPolicy::shared_local_default("research-gov")
        };
        let mut state = ServiceState {
            profiles: std::collections::BTreeMap::from([(
                "research-gov".to_string(),
                BrowserProfile {
                    id: "research-gov".to_string(),
                    access_policy: Some(policy),
                    ..BrowserProfile::default()
                },
            )]),
            browsers: std::collections::BTreeMap::from([(
                "browser:shared".to_string(),
                BrowserProcess {
                    id: "browser:shared".to_string(),
                    profile_id: Some("research-gov".to_string()),
                    ..BrowserProcess::default()
                },
            )]),
            tabs: std::collections::BTreeMap::from([(
                "tab:fieldwork".to_string(),
                BrowserTab {
                    id: "tab:fieldwork".to_string(),
                    browser_id: "browser:shared".to_string(),
                    profile_access: Some(ProfileChildAccess {
                        subject_id: Some("client:fieldwork".to_string()),
                        identity_assurance: ProfileIdentityAssurance::SelfDeclared,
                        connection_instance_id: Some("connection:fieldwork".to_string()),
                        connection_state: ProfileConnectionState::Disconnected,
                        permissions: vec![ProfilePermission::TabControlOwn],
                        ..ProfileChildAccess::default()
                    }),
                    ..BrowserTab::default()
                },
            )]),
            ..ServiceState::default()
        };
        state.refresh_service_tab_handles();
        store.save(&state).unwrap();
        let target = ProfilePolicyTarget {
            mode: ProfileAccessMode::Restricted,
            default_permissions: Vec::new(),
            grants: vec![admin_grant],
        };

        let started = mutate_profile_policy_in_repository(
            &repository,
            ProfilePolicyMutationInput {
                profile_id: "research-gov",
                expected_revision: 7,
                target: target.clone(),
                subject_id: Some("principal:admin"),
                assurance: ProfileIdentityAssurance::RegisteredCapability,
                eviction_mode: Some(ProfileEvictionMode::ForceImmediate),
                grace_deadline: None,
                now: "2026-09-02T18:00:00Z",
            },
        )
        .expect("occupied narrowing should persist a drain");
        assert_eq!(started.blocking_occupancy, vec!["tab:fieldwork"]);
        let persisted_drain = store.load().unwrap();
        assert_eq!(
            persisted_drain.profiles["research-gov"]
                .access_policy
                .as_ref()
                .unwrap()
                .state,
            ProfileAccessPolicyState::Draining
        );
        let eviction_plan = started
            .eviction_plan
            .as_ref()
            .expect("forced drain should create an exact eviction plan");
        let authorization = persisted_drain
            .profile_lifecycle_authorizations
            .values()
            .find(|authorization| authorization.authorization_id == eviction_plan.plan_id)
            .expect("forced drain should persist its lifecycle authorization atomically");
        assert_eq!(authorization.profile_id, "research-gov");
        assert_eq!(authorization.policy_revision, 7);
        assert_eq!(
            authorization.target_resource_ids,
            vec!["tab:fieldwork".to_string()]
        );

        repository
            .mutate(|state| {
                // Runtime release retains the historical tab and its child ACL.
                state.tabs.get_mut("tab:fieldwork").unwrap().lifecycle =
                    super::super::service_model::TabLifecycle::Closed;
                Ok(())
            })
            .unwrap();
        let completed = mutate_profile_policy_in_repository(
            &repository,
            ProfilePolicyMutationInput {
                profile_id: "research-gov",
                expected_revision: 7,
                target,
                subject_id: Some("principal:admin"),
                assurance: ProfileIdentityAssurance::RegisteredCapability,
                eviction_mode: None,
                grace_deadline: None,
                now: "2026-09-02T18:01:00Z",
            },
        )
        .expect("drained narrowing should commit");
        assert_eq!(completed.policy.revision, 8);
        assert_eq!(completed.policy.state, ProfileAccessPolicyState::Active);
        assert!(store.load().unwrap().tabs.contains_key("tab:fieldwork"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
#[allow(dead_code, unused_imports)]
pub(crate) mod service_commands {
    use crate::native::action_runtime::runtime::{
        is_stale_page_session_error, optional_command_string, recover_browser_command_channel,
        relaunch_and_restore_page, service_browser_id,
        validate_service_tab_handle_for_current_session,
        validate_service_tab_handle_route_for_current_session, DaemonState, FetchPausedRequest,
        HarEntry, MouseState, RouteEntry, RouteResponse, TrackedRequest,
        AUTH_LOGIN_PREFERRED_SELECTOR_WINDOW_MS, AUTH_LOGIN_SELECTOR_POLL_INTERVAL_MS,
        AUTH_LOGIN_WAIT_UNTIL,
    };
    use crate::native::providers;
    use crate::native::remote_view::{
        display_allocation_id_for_route_pool_entry, normalize_remote_view_open_intent,
        plan_remote_view_acquisition, readiness_state, route_binding_readiness,
        route_bound_display_content, route_display_content, visible_browser_window_proof,
        RemoteViewAcquisitionPlan, RemoteViewRouteBinding,
    };
    use crate::native::service_access::required_service_config_id;
    use crate::native::service_config::{
        delete_persisted_monitor, delete_persisted_profile, delete_persisted_provider,
        delete_persisted_session, delete_persisted_site_policy,
        mutate_profile_policy_in_repository, reset_persisted_monitor_failures,
        update_persisted_monitor_state, update_persisted_profile_freshness,
        update_persisted_profile_seeding_handoff,
        upsert_persisted_browser_capability_registry_record, upsert_persisted_monitor,
        upsert_persisted_profile, upsert_persisted_provider, upsert_persisted_session,
        upsert_persisted_site_policy, ProfilePolicyMutationInput,
    };
    use crate::native::service_diagnostics::truncate_utf8;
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
    use crate::native::service_profile_access_policy::{
        profile_policy_target_for_preset, ProfileAccessMode, ProfileAccessPreset,
        ProfileEvictionMode, ProfileIdentityAssurance, ProfilePolicyTarget,
    };
    use crate::native::service_store::{LockedServiceStateRepository, ServiceStateRepository};
    use crate::native::state;
    use crate::runtime_profile::{
        clear_runtime_state, looks_like_path, read_devtools_port, read_runtime_state,
        runtime_profile_user_data_dir,
    };
    use serde::{Deserialize, Serialize};
    use serde_json::{json, Map, Value};
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use time::{format_description::well_known::Rfc3339, OffsetDateTime};
    pub(crate) async fn handle_service_profile_upsert(cmd: &Value) -> Result<Value, String> {
        let profile_id = required_service_config_id(cmd, "profileId")?;
        let body = cmd.get("profile").cloned().ok_or("Missing profile")?;
        let profile = upsert_persisted_profile(profile_id, body)?;
        Ok(json!({ "id" : profile_id, "profile" : profile, "upserted" : true, }))
    }
    pub(crate) async fn handle_service_profile_freshness_update(
        cmd: &Value,
    ) -> Result<Value, String> {
        let profile_id = required_service_config_id(cmd, "profileId")?;
        let body = cmd.get("freshness").cloned().ok_or("Missing freshness")?;
        let profile = update_persisted_profile_freshness(profile_id, body)?;
        Ok(json!({ "id" : profile_id, "profile" : profile, "upserted" : true, }))
    }
    pub(crate) async fn handle_service_profile_seeding_handoff_update(
        cmd: &Value,
    ) -> Result<Value, String> {
        let profile_id = required_service_config_id(cmd, "profileId")?;
        let body = cmd
            .get("handoff")
            .cloned()
            .ok_or("Missing profile seeding handoff")?;
        let handoff = update_persisted_profile_seeding_handoff(profile_id, body)?;
        let repository = LockedServiceStateRepository::default_json()?;
        let mut service_state = repository.load_snapshot()?;
        service_state.refresh_profile_readiness();
        let response = service_profile_seeding_handoff(
            &service_state,
            profile_id,
            Some(handoff.target_service_id.as_str()),
        )?;
        Ok(json!(
            { "id" : handoff.id, "profileId" : profile_id, "targetServiceId" :
            handoff.target_service_id, "handoff" : handoff, "seedingHandoff" :
            response, "updated" : true, }
        ))
    }
    pub(crate) async fn handle_service_profile_delete(cmd: &Value) -> Result<Value, String> {
        let profile_id = required_service_config_id(cmd, "profileId")?;
        let removed = delete_persisted_profile(profile_id)?;
        Ok(json!(
            { "id" : profile_id, "deleted" : removed.is_some(), "profile" : removed,
            }
        ))
    }
    pub(crate) async fn handle_service_profile_policy_mutate(cmd: &Value) -> Result<Value, String> {
        let profile_id = required_service_config_id(cmd, "profileId")?;
        let expected_revision = cmd
            .get("expectedRevision")
            .and_then(Value::as_u64)
            .ok_or("service_profile_policy_mutate requires expectedRevision")?;
        let target = match (
            cmd.get("targetPolicy"),
            cmd.get("mode").or_else(|| cmd.get("preset")),
        ) {
            (Some(_), Some(_)) => {
                return Err(
                    "service_profile_policy_mutate accepts targetPolicy or mode and preset, not both"
                        .to_string(),
                );
            }
            (Some(target), None) => serde_json::from_value::<ProfilePolicyTarget>(target.clone())
                .map_err(|error| format!("Invalid targetPolicy: {error}"))?,
            (None, Some(_)) => {
                let mode = serde_json::from_value::<ProfileAccessMode>(
                    cmd.get("mode")
                        .cloned()
                        .ok_or("service_profile_policy_mutate preset requires mode")?,
                )
                .map_err(|error| format!("Invalid mode: {error}"))?;
                let preset = serde_json::from_value::<ProfileAccessPreset>(
                    cmd.get("preset")
                        .cloned()
                        .ok_or("service_profile_policy_mutate mode requires preset")?,
                )
                .map_err(|error| format!("Invalid preset: {error}"))?;
                profile_policy_target_for_preset(mode, preset)
            }
            (None, None) => {
                return Err(
                    "service_profile_policy_mutate requires targetPolicy or mode and preset"
                        .to_string(),
                );
            }
        };
        let eviction_mode = cmd
            .get("evictionMode")
            .cloned()
            .map(serde_json::from_value::<ProfileEvictionMode>)
            .transpose()
            .map_err(|error| format!("Invalid evictionMode: {error}"))?;
        let authenticated_subject = cmd
            .get("servicePrincipalId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        let subject_id = authenticated_subject.or_else(|| {
            cmd.get("clientSubjectId")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        });
        let assurance = if authenticated_subject.is_some() {
            ProfileIdentityAssurance::RegisteredCapability
        } else if subject_id.is_some() {
            ProfileIdentityAssurance::SelfDeclared
        } else {
            ProfileIdentityAssurance::Unknown
        };
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|error| format!("Could not format profile policy timestamp: {error}"))?;
        let repository = LockedServiceStateRepository::default_json()?;
        let result = mutate_profile_policy_in_repository(
            &repository,
            ProfilePolicyMutationInput {
                profile_id,
                expected_revision,
                target,
                subject_id,
                assurance,
                eviction_mode,
                grace_deadline: optional_command_string(cmd, "graceDeadline"),
                now: &now,
            },
        )?;
        Ok(json!({
            "profileId": profile_id,
            "outcome": result.outcome,
            "policy": result.policy,
            "blockingOccupancy": result.blocking_occupancy,
            "evictionPlan": result.eviction_plan,
            "evictionReceipt": result.eviction_receipt,
            "receipt": result.receipt,
        }))
    }
    pub(crate) async fn handle_service_site_policy_upsert(cmd: &Value) -> Result<Value, String> {
        let site_policy_id = required_service_config_id(cmd, "sitePolicyId")?;
        let body = cmd.get("sitePolicy").cloned().ok_or("Missing sitePolicy")?;
        let site_policy = upsert_persisted_site_policy(site_policy_id, body)?;
        Ok(json!(
            { "id" : site_policy_id, "sitePolicy" : site_policy, "upserted" : true, }
        ))
    }
    pub(crate) async fn handle_service_site_policy_delete(cmd: &Value) -> Result<Value, String> {
        let site_policy_id = required_service_config_id(cmd, "sitePolicyId")?;
        let removed = delete_persisted_site_policy(site_policy_id)?;
        Ok(json!(
            { "id" : site_policy_id, "deleted" : removed.is_some(), "sitePolicy" :
            removed, }
        ))
    }
}
pub(crate) use service_commands::*;
