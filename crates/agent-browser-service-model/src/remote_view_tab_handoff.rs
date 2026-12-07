//! Logical operator handoffs independent of provider routes and browser placement.

use serde::{Deserialize, Serialize};

use crate::{
    BrowserSessionState, ManagedBrowserInstance, ManagedBrowserSession, ManagedBrowserTab,
    ServiceTimeOrigin,
};

const DEFAULT_DISPOSABLE_LINK_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

/// Persisted profile-aware retention for newly issued links.
/// Changes apply to newly issued links, never rewriting an existing expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserRetentionPolicy {
    pub durable_handoff_ttl_ms: Option<u64>,
    /// A legacy null selects the current disposable default. An explicit zero
    /// preserves the operator's perpetual override across restarts.
    pub disposable_handoff_ttl_ms: Option<u64>,
    pub disposable_inactivity_ms: u64,
}
impl Default for BrowserRetentionPolicy {
    fn default() -> Self {
        Self {
            durable_handoff_ttl_ms: None,
            disposable_handoff_ttl_ms: Some(DEFAULT_DISPOSABLE_LINK_LIFETIME_MS),
            disposable_inactivity_ms: 24 * 60 * 60 * 1_000,
        }
    }
}
impl BrowserRetentionPolicy {
    pub fn handoff_lifetime_ms(&self, disposable: bool) -> Option<u64> {
        if disposable {
            let ttl = self
                .disposable_handoff_ttl_ms
                .unwrap_or(DEFAULT_DISPOSABLE_LINK_LIFETIME_MS);
            (ttl > 0).then_some(ttl)
        } else {
            self.durable_handoff_ttl_ms
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.durable_handoff_ttl_ms == Some(0) || self.disposable_inactivity_ms == 0 {
            return Err("browser_retention_policy_invalid".into());
        }
        Ok(())
    }
}

/// Immutable owner-minted lifetime, independent of guest activity timestamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewHandoffRetentionTime {
    pub origin: ServiceTimeOrigin,
    pub lifetime_ms: u64,
}

/// A durable handoff addresses one logical session and tab, never a desktop URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewTabHandoff {
    pub id: String,
    pub session_id: String,
    pub tab_id: String,
    /// Link retention is independent of browser idle and native viewer lifetimes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// Qualified mint provenance; absent on legacy finite records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_time: Option<RemoteViewHandoffRetentionTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<RemoteViewTabView>,
    /// Task intent survives automatic tab expiry and history compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<RemoteViewTabHandoffResumeIntent>,
    /// A frozen creation request prevents duplicate tabs after an uncertain effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recreation: Option<RemoteViewTabHandoffRecreation>,
    /// Explicit same-link reconstruction choice; old readers safely ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopen: Option<RemoteViewTabHandoffReopen>,
    /// Automatic retirement permits recreation; explicit close remains distinct.
    #[serde(default)]
    pub target_expired: bool,
    /// Private provider correlation, separate from link validity and access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_observation: Option<RemoteViewTabNativeObservation>,
}

/// Intent precedes provider registration so an uncertain reply uses the same
/// key after restart. The digest pins physical browser and exact tab identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewTabNativeObservation {
    pub target_digest: String,
    pub provider_target: crate::RemoteViewApplicationTarget,
    pub idempotency_key: String,
    pub observation: Option<crate::RemoteViewNativeHandoffObservation>,
}

/// Mutable activity timestamps and session bookkeeping do not change physical
/// identity. Recreated tabs, browser processes or desktop generations do.
pub fn remote_view_native_target_digest(
    handoff_id: &str,
    target: &RemoteViewTabHandoffTarget,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let identity = serde_json::json!({
        "handoffId":handoff_id,"sessionId":target.session.id,"tabId":target.tab.id,
        "targetId":target.tab.target_id,"browserId":target.browser.id,
        "profileId":target.browser.profile_id,"pid":target.browser.pid,
        "cdpEndpoint":target.browser.cdp_endpoint,
        "desktop":target.browser.desktop.as_ref().map(|desktop| (&desktop.desktop_id, desktop.generation)),
    });
    let bytes = serde_json::to_vec(&identity).map_err(|_| "remote_view_native_target_invalid")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewTabHandoffResumeIntent {
    pub session_name: String,
    pub profile_id: String,
    pub disposable_policy_id: Option<String>,
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_lifetime: Option<crate::BrowserTabLifetime>,
    /// Preserve original descriptive context through automatic target recreation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_metadata: Option<crate::BrowserTaskMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewTabHandoffRecreation {
    pub request_id: String,
    pub requested_at_ms: u64,
}

/// Choice bound to one frozen reconstruction, then its published exact tab.
/// The pending interaction survives a host restart after tab publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteViewTabHandoffReopen {
    pub request_id: String,
    pub fresh_profile: bool,
    pub reopened_tab_id: Option<String>,
}

/// A request retained before issuance, with its qualified outcome when known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteViewTabView {
    pub idempotency_key: String,
    pub issuance: Option<crate::RemoteViewApplicationViewIssuance>,
}

/// Current joined browser identity; presentation issuance belongs to the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteViewTabHandoffTarget {
    pub session: ManagedBrowserSession,
    pub tab: ManagedBrowserTab,
    pub browser: ManagedBrowserInstance,
}

/// Retain exactly one stable binding for a live tab. Conflicting IDs are rejected
/// before changing the aggregate. The host must publish this aggregate atomically.
pub fn retain_remote_view_tab_handoff(
    state: &mut BrowserSessionState,
    handoff_id: &str,
    session_id: &str,
    tab_id: &str,
) -> Result<RemoteViewTabHandoff, String> {
    retain_remote_view_tab_handoff_at(state, handoff_id, session_id, tab_id, 0)
}

/// Reuse a live link or retain a new opaque link after expiry, keeping the expired
/// record so its old URL remains rejected. Browser and target identity stay intact.
pub fn retain_remote_view_tab_handoff_at(
    state: &mut BrowserSessionState,
    handoff_id: &str,
    session_id: &str,
    tab_id: &str,
    now_ms: u64,
) -> Result<RemoteViewTabHandoff, String> {
    let proposed = RemoteViewTabHandoff::for_tab(state, handoff_id, session_id, tab_id)?;
    if state.remote_view_tab_handoffs.contains_key(handoff_id) {
        return Ok(proposed);
    }
    if let Some(existing) = state.remote_view_tab_handoffs.values().find(|record| {
        record.session_id == session_id
            && record.tab_id == tab_id
            && record.check_link_at(now_ms).is_ok()
    }) {
        return Ok(existing.clone());
    }
    state
        .remote_view_tab_handoffs
        .insert(handoff_id.into(), proposed.clone());
    Ok(proposed)
}

/// Resolve the retained tab, not the session's mutable current tab. Missing or
/// deliberately closed tabs cannot silently become a replacement target.
pub fn resolve_remote_view_tab_handoff(
    state: &BrowserSessionState,
    handoff_id: &str,
) -> Result<RemoteViewTabHandoffTarget, String> {
    let record = state
        .remote_view_tab_handoffs
        .get(handoff_id)
        .ok_or("remote_view_tab_handoff_missing")?;
    if record.id != handoff_id {
        return Err("remote_view_tab_handoff_record_conflict".into());
    }
    join(state, record)
}

/// Read task intent before owner recovery without substituting a current tab.
/// Legacy records can derive intent from retained terminal history, but only
/// after positively identifying automatic expiry of their addressed target.
pub fn remote_view_handoff_resume_intent(
    state: &BrowserSessionState,
    handoff_id: &str,
    now_ms: u64,
) -> Result<RemoteViewTabHandoffResumeIntent, String> {
    handoff_resume_intent(state, handoff_id, now_ms, false, None)
}

/// Read retained intent for an explicit authenticated reopen. This does not
/// authorize an effect; the owner freezes the choice and verifies profile data.
pub fn remote_view_handoff_reopen_intent(
    state: &BrowserSessionState,
    handoff_id: &str,
    now_ms: u64,
) -> Result<RemoteViewTabHandoffResumeIntent, String> {
    handoff_resume_intent(state, handoff_id, now_ms, true, None)
}

fn handoff_resume_intent(
    state: &BrowserSessionState,
    handoff_id: &str,
    _now_ms: u64,
    explicit_reopen: bool,
    current: Option<&ServiceTimeOrigin>,
) -> Result<RemoteViewTabHandoffResumeIntent, String> {
    let link = state
        .remote_view_tab_handoffs
        .get(handoff_id)
        .ok_or("remote_view_tab_handoff_missing")?;
    if link.id != handoff_id {
        return Err("remote_view_tab_handoff_record_conflict".into());
    }
    link.check_link_with_time(current)?;
    let live = resolve_remote_view_tab_handoff(state, handoff_id);
    if let Ok(target) = live.as_ref() {
        return Ok(RemoteViewTabHandoffResumeIntent {
            tab_lifetime: state.tab_lifetimes.get(&link.tab_id).cloned(),
            task_metadata: state.tab_metadata.get(&link.tab_id).cloned(),
            session_name: target.session.name.clone(),
            profile_id: target.session.profile_id.clone(),
            disposable_policy_id: state
                .disposable_profiles
                .get(&target.session.profile_id)
                .map(|allocation| allocation.policy_id.clone()),
            url: link
                .resume
                .as_ref()
                .and_then(|intent| intent.url.clone())
                .or_else(|| {
                    state
                        .navigation_history
                        .iter()
                        .filter(|row| row.tab_id == link.tab_id)
                        .max_by_key(|row| row.visited_at_ms)
                        .map(|row| row.url.clone())
                }),
        });
    }
    if !matches!(
        live.as_ref().unwrap_err().as_str(),
        "remote_view_tab_handoff_session_unavailable"
            | "remote_view_tab_handoff_tab_unavailable"
            | "remote_view_tab_handoff_browser_unavailable"
    ) {
        return Err(live.unwrap_err());
    }
    let ended = state
        .session_history
        .iter()
        .rev()
        .find(|session| session.id == link.session_id);
    let automatic =
        ended.is_some_and(|session| session.reason != crate::SessionEndReason::ExplicitClose);
    let pending_reopen = link
        .reopen
        .as_ref()
        .zip(link.recreation.as_ref())
        .is_some_and(|(choice, pending)| choice.request_id == pending.request_id);
    if !link.target_expired && !automatic && !pending_reopen {
        if ended.is_some_and(|session| session.reason == crate::SessionEndReason::ExplicitClose) {
            if !explicit_reopen {
                return Err("remote_view_handoff_reopen_required".into());
            }
        } else {
            return Err(live.unwrap_err());
        }
    }
    if let Some(intent) = &link.resume {
        return Ok(intent.clone());
    }
    let ended = ended.ok_or("remote_view_handoff_resume_intent_missing")?;
    Ok(RemoteViewTabHandoffResumeIntent {
        tab_lifetime: state.tab_lifetimes.get(&link.tab_id).cloned(),
        task_metadata: state.tab_metadata.get(&link.tab_id).cloned(),
        session_name: ended.name.clone(),
        profile_id: ended.profile_id.clone(),
        disposable_policy_id: state
            .disposable_profiles
            .get(&ended.profile_id)
            .map(|allocation| allocation.policy_id.clone()),
        url: state
            .navigation_history
            .iter()
            .filter(|row| row.tab_id == link.tab_id)
            .max_by_key(|row| row.visited_at_ms)
            .map(|row| row.url.clone()),
    })
}

fn join(
    state: &BrowserSessionState,
    record: &RemoteViewTabHandoff,
) -> Result<RemoteViewTabHandoffTarget, String> {
    let session = state
        .sessions
        .get(&record.session_id)
        .ok_or("remote_view_tab_handoff_session_unavailable")?;
    let tab = state
        .tabs
        .get(&record.tab_id)
        .ok_or("remote_view_tab_handoff_tab_unavailable")?;
    let browser = state
        .browsers
        .get(&session.browser_id)
        .ok_or("remote_view_tab_handoff_browser_unavailable")?;
    if session.id != record.session_id
        || tab.id != record.tab_id
        || tab.session_id != session.id
        || tab.browser_id != browser.id
        || browser.id != session.browser_id
        || browser.profile_id != session.profile_id
        || !browser.active_session_ids.contains(&session.id)
        || tab.target_id.is_empty()
    {
        return Err("remote_view_tab_handoff_identity_conflict".into());
    }
    Ok(RemoteViewTabHandoffTarget {
        session: session.clone(),
        tab: tab.clone(),
        browser: browser.clone(),
    })
}

/// Historical finite TTL retained for explicit compatibility callers.
/// Profile-specific defaults are owned by BrowserRetentionPolicy.
pub const DEFAULT_REMOTE_VIEW_HANDOFF_TTL_MS: u64 = 24 * 60 * 60 * 1_000;

impl RemoteViewTabHandoff {
    /// Prepare an exact binding before publication. The caller can qualify a new
    /// link's lifetime before any uninitialized record becomes visible.
    pub fn for_tab(
        state: &BrowserSessionState,
        handoff_id: &str,
        session_id: &str,
        tab_id: &str,
    ) -> Result<Self, String> {
        if handoff_id.is_empty()
            || handoff_id.len() > 128
            || !handoff_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("remote_view_tab_handoff_id_invalid".into());
        }
        let proposed = RemoteViewTabHandoff {
            id: handoff_id.into(),
            session_id: session_id.into(),
            tab_id: tab_id.into(),
            view: None,
            created_at_ms: None,
            expires_at_ms: None,
            retention_time: None,
            resume: None,
            recreation: None,
            reopen: None,
            target_expired: false,
            native_observation: None,
        };
        join(state, &proposed)?;
        if let Some(existing) = state.remote_view_tab_handoffs.get(handoff_id) {
            return if existing.id == proposed.id
                && existing.session_id == proposed.session_id
                && existing.tab_id == proposed.tab_id
            {
                Ok(existing.clone())
            } else {
                Err("remote_view_tab_handoff_id_conflict".into())
            };
        }
        Ok(proposed)
    }
    /// Initialize once. Reading or reopening a link never renews its lifetime.
    pub fn initialize_link_retention(&mut self, now_ms: u64, ttl_ms: u64) -> Result<(), String> {
        self.initialize_profile_retention(now_ms, Some(ttl_ms))
    }

    /// Initialize a new link once; None retains a link without expiry.
    /// The creation marker distinguishes an initialized unlimited link from a
    /// legacy record awaiting its one-time creation-metadata migration.
    pub fn initialize_profile_retention(
        &mut self,
        now_ms: u64,
        ttl_ms: Option<u64>,
    ) -> Result<(), String> {
        let expiry = ttl_ms.map(|ttl| link_expiry(now_ms, ttl)).transpose()?;
        if self.created_at_ms.is_none() {
            self.created_at_ms = Some(now_ms);
            if self.expires_at_ms.is_none() {
                self.expires_at_ms = expiry;
            }
        }
        Ok(())
    }

    /// Guest/legacy instants never establish finite link validity.
    pub fn check_link_at(&self, _now_ms: u64) -> Result<(), String> {
        self.check_link_with_time(None)
    }

    pub fn check_link_with_time(&self, current: Option<&ServiceTimeOrigin>) -> Result<(), String> {
        let Some(expiry) = self.expires_at_ms else {
            return Ok(());
        };
        let retained = self
            .retention_time
            .as_ref()
            .ok_or("remote_view_handoff_legacy_time_unqualified")?;
        let expected = retained
            .origin
            .deadline_ms(retained.lifetime_ms)
            .map_err(|_| "remote_view_handoff_time_evidence_invalid")?;
        if expiry != expected {
            return Err("remote_view_handoff_time_evidence_invalid".into());
        }
        let current = current.ok_or("remote_view_handoff_time_unqualified")?;
        current
            .validate()
            .map_err(|_| "remote_view_handoff_time_evidence_invalid")?;
        if current.earliest_utc_ms >= expiry {
            return Err("remote_view_handoff_expired".into());
        }
        if current.latest_utc_ms >= expiry {
            return Err("remote_view_handoff_time_uncertain".into());
        }
        Ok(())
    }

    /// Keep reconstruction evidence until the service can establish that the
    /// link expired. An unqualified clock or legacy deadline still pins it.
    pub fn pins_history_at(&self, current: &ServiceTimeOrigin) -> bool {
        !matches!(self.check_link_with_time(Some(current)), Err(error) if error == "remote_view_handoff_expired")
    }

    /// Explicit authorized same-link renewal can replace a legacy or expired
    /// lifetime. It does not renew authentication, target or input authority.
    pub fn renew_link_lifetime(
        &mut self,
        origin: Option<ServiceTimeOrigin>,
        lifetime_ms: u64,
    ) -> Result<(), String> {
        let retained = if lifetime_ms == 0 {
            None
        } else {
            let origin = origin.ok_or("remote_view_handoff_time_unqualified")?;
            origin
                .deadline_ms(lifetime_ms)
                .map_err(|cause| format!("remote_view_handoff_time_unqualified:cause={cause}"))?;
            Some(RemoteViewHandoffRetentionTime {
                origin,
                lifetime_ms,
            })
        };
        let expiry = retained
            .as_ref()
            .map(|time| time.origin.deadline_ms(time.lifetime_ms))
            .transpose()
            .map_err(str::to_owned)?;
        if let Some(time) = &retained {
            self.created_at_ms
                .get_or_insert(time.origin.earliest_utc_ms);
        }
        self.expires_at_ms = expiry;
        self.retention_time = retained;
        Ok(())
    }

    pub fn qualified_resume_intent(
        state: &BrowserSessionState,
        id: &str,
        current: Option<&ServiceTimeOrigin>,
        explicit_reopen: bool,
    ) -> Result<RemoteViewTabHandoffResumeIntent, String> {
        handoff_resume_intent(state, id, 0, explicit_reopen, current)
    }

    /// Extend only a currently qualified valid finite link. The earlier
    /// immutable origin is retained unless this explicitly requested extension
    /// actually increases its deadline.
    pub fn extend_qualified_retention(
        &mut self,
        current: ServiceTimeOrigin,
        lifetime_ms: u64,
    ) -> Result<(), String> {
        self.check_link_with_time(Some(&current))?;
        if self.created_at_ms.is_some() && self.expires_at_ms.is_none() {
            return Ok(());
        }
        let proposed = current
            .deadline_ms(lifetime_ms)
            .map_err(|cause| format!("remote_view_handoff_time_unqualified:cause={cause}"))?;
        if self.expires_at_ms.is_none_or(|prior| proposed > prior) {
            self.renew_link_lifetime(Some(current), lifetime_ms)?;
        }
        Ok(())
    }

    /// Ensure at least the requested remaining TTL, preserving a longer expiry.
    /// This changes only the link; it neither touches sessions nor viewer access.
    pub fn extend_link_retention(&mut self, now_ms: u64, ttl_ms: u64) -> Result<(), String> {
        self.check_link_at(now_ms)?;
        let expiry = link_expiry(now_ms, ttl_ms)?;
        if self.created_at_ms.is_some() && self.expires_at_ms.is_none() {
            return Ok(());
        }
        self.initialize_link_retention(now_ms, ttl_ms)?;
        self.expires_at_ms = Some(self.expires_at_ms.unwrap_or(expiry).max(expiry));
        Ok(())
    }

    /// Set this valid link's remaining lifetime without changing its target.
    /// Zero selects perpetual validity; positive durations replace the expiry.
    /// Invalid deadlines reject before changing creation or expiry metadata.
    pub fn set_link_lifetime(&mut self, now_ms: u64, ttl_ms: u64) -> Result<(), String> {
        self.check_link_at(now_ms)?;
        let expiry = if ttl_ms == 0 {
            None
        } else {
            Some(link_expiry(now_ms, ttl_ms)?)
        };
        self.created_at_ms.get_or_insert(now_ms);
        self.expires_at_ms = expiry;
        Ok(())
    }
}

fn link_expiry(now_ms: u64, ttl_ms: u64) -> Result<u64, String> {
    if ttl_ms == 0 {
        return Err("remote_view_handoff_ttl_invalid".into());
    }
    now_ms
        .checked_add(ttl_ms)
        .ok_or_else(|| "remote_view_handoff_ttl_invalid".into())
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn legacy_disposable_default_and_explicit_overrides_select_new_link_lifetimes() {
        for (stored, expected) in [
            (
                serde_json::Value::Null,
                Some(DEFAULT_DISPOSABLE_LINK_LIFETIME_MS),
            ),
            (serde_json::json!(0), None),
            (serde_json::json!(2500), Some(2500)),
        ] {
            let policy: BrowserRetentionPolicy = serde_json::from_value(serde_json::json!({
                "durableHandoffTtlMs":null, "disposableHandoffTtlMs":stored, "disposableInactivityMs":86400000,
            })).unwrap();
            policy.validate().unwrap();
            assert_eq!(policy.handoff_lifetime_ms(true), expected);
            assert_eq!(policy.handoff_lifetime_ms(false), None);
            let restarted: BrowserRetentionPolicy =
                serde_json::from_value(serde_json::to_value(policy).unwrap()).unwrap();
            assert_eq!(restarted.handoff_lifetime_ms(true), expected);
        }
    }

    #[test]
    fn handoff_link_retention_migrates_once_extends_and_expires_without_changing_target() {
        let mut link: RemoteViewTabHandoff =
            serde_json::from_str(r#"{"id":"link","sessionId":"session","tabId":"tab"}"#).unwrap();
        link.initialize_link_retention(100, 10).unwrap();
        link.initialize_link_retention(105, 10).unwrap();
        assert_eq!(
            (link.created_at_ms, link.expires_at_ms),
            (Some(100), Some(110))
        );
        assert_eq!(
            link.check_link_at(100).unwrap_err(),
            "remote_view_handoff_legacy_time_unqualified"
        );
        let origin = |ms| ServiceTimeOrigin::new("service-epoch".into(), ms, ms).unwrap();
        link.renew_link_lifetime(Some(origin(100)), 10).unwrap();
        link.extend_qualified_retention(origin(105), 20).unwrap();
        assert_eq!(link.expires_at_ms, Some(125));
        link.extend_qualified_retention(origin(106), 1).unwrap();
        assert_eq!(link.expires_at_ms, Some(125));
        assert!(link.check_link_with_time(Some(&origin(124))).is_ok());
        assert!(link.pins_history_at(&origin(124)));
        assert!(!link.pins_history_at(&origin(125)));
        let mut overlap = origin(124);
        overlap.latest_utc_ms = 126;
        assert!(link.pins_history_at(&overlap));
        assert_eq!(
            link.check_link_with_time(Some(&overlap)).unwrap_err(),
            "remote_view_handoff_time_uncertain"
        );
        let mut next_epoch = origin(124);
        next_epoch.epoch = "new-qualified-service-epoch".into();
        assert!(link.check_link_with_time(Some(&next_epoch)).is_ok());
        assert_eq!(
            link.check_link_with_time(Some(&origin(125))).unwrap_err(),
            "remote_view_handoff_expired"
        );
        let before = link.clone();
        assert!(link.extend_qualified_retention(origin(125), 20).is_err());
        assert_eq!(link, before);
        assert_eq!((&*link.session_id, &*link.tab_id), ("session", "tab"));
        assert_eq!(
            serde_json::from_value::<RemoteViewTabHandoff>(serde_json::to_value(&link).unwrap())
                .unwrap(),
            link
        );
    }

    #[test]
    fn handoff_link_retention_rejects_zero_and_overflow_without_mutation() {
        let mut link: RemoteViewTabHandoff =
            serde_json::from_str(r#"{"id":"link","sessionId":"session","tabId":"tab"}"#).unwrap();
        let before = link.clone();
        for (now, ttl) in [(1, 0), (u64::MAX, 1)] {
            assert!(link.initialize_link_retention(now, ttl).is_err());
            assert_eq!(link, before);
        }
    }
}
