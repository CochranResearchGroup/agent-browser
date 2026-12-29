//! Durable application effect custody. Recording an intent or attempt grants
//! no close authority; runtime owners retain exact physical and activity checks.
use crate::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserIdleRetirementStoreError {
    Unavailable,
    InvalidRecord,
    Conflict,
    ActivityActive,
    /// Current activity admission rejected a specific observed fact.
    ActivityAdmission(BrowserActivityAdmissionConflict),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserActivityAdmissionConflict {
    ExpectedIdentityChanged,
    CurrentIdentityChanged,
    CurrentBrowserMissing,
    CurrentProcessChanged,
    CurrentEndpointChanged,
    CurrentProfileChanged,
    CurrentDesktopChanged,
    BrowserRetired,
    RequestAlreadyRecorded,
    RetirementActive,
}
type Result<T> = std::result::Result<T, BrowserIdleRetirementStoreError>;

pub fn state_digest(state: &BrowserSessionState) -> Result<String> {
    serde_json::to_vec(state)
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
        .map_err(|_| BrowserIdleRetirementStoreError::InvalidRecord)
}
fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserIdleRetirementScope {
    pub browser: ManagedBrowserInstance,
    /// Immutable original launch evidence. Missing legacy custody stays missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_identity: Option<RecordedProcessIdentity>,
    pub tabs: Vec<ManagedBrowserTab>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserIdleRetirementIntent {
    pub id: String,
    pub baseline_digest: String,
    pub provider: RemoteViewIdleRetirementIntent,
    pub scopes: Vec<BrowserIdleRetirementScope>,
}
impl BrowserIdleRetirementIntent {
    pub fn new(
        id: &str,
        provider: RemoteViewIdleRetirementIntent,
        state: &BrowserSessionState,
        browser_ids: &[String],
    ) -> Result<Self> {
        let mut scopes = Vec::new();
        for id in browser_ids {
            let browser = state
                .browsers
                .get(id)
                .ok_or(BrowserIdleRetirementStoreError::Conflict)?
                .clone();
            let tabs = state
                .tabs
                .values()
                .filter(|tab| tab.browser_id == *id)
                .cloned()
                .collect();
            scopes.push(BrowserIdleRetirementScope {
                browser,
                process_identity: None,
                tabs,
            });
        }
        scopes.sort_by(|a, b| a.browser.id.cmp(&b.browser.id));
        let intent = Self {
            id: id.into(),
            baseline_digest: state_digest(state)?,
            provider,
            scopes,
        };
        intent.validate()?;
        Ok(intent)
    }
    pub fn validate(&self) -> Result<()> {
        self.provider
            .validate()
            .map_err(|_| BrowserIdleRetirementStoreError::InvalidRecord)?;
        if !crate::remote_view_application_response::uuid(&self.id)
            || !digest(&self.baseline_digest)
            || self.scopes.is_empty()
        {
            return Err(BrowserIdleRetirementStoreError::InvalidRecord);
        }
        let mut browsers = BTreeSet::new();
        let mut tabs = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for scope in &self.scopes {
            let browser = &scope.browser;
            let desktop = browser
                .desktop
                .as_ref()
                .ok_or(BrowserIdleRetirementStoreError::InvalidRecord)?;
            if browser.id.is_empty()
                || browser.profile_id.is_empty()
                || browser.pid == 0
                || (browser.cdp_endpoint.is_empty()
                    && (browser.desktop.is_none()
                        || scope.tabs.len() != 1
                        || scope.tabs[0].target_id != format!("manual-window:{}", browser.id)))
                || !browsers.insert(&browser.id)
                || desktop.desktop_id != self.provider.assignment.desktop_id
                || desktop.generation != self.provider.assignment.generation
                || scope.process_identity.as_ref().is_some_and(|identity| {
                    identity.pid != browser.pid
                        || identity.start_token.trim().is_empty()
                        || identity
                            .executable_path
                            .as_ref()
                            .is_none_or(|path| path.trim().is_empty())
                })
            {
                return Err(BrowserIdleRetirementStoreError::InvalidRecord);
            }
            for tab in &scope.tabs {
                if tab.browser_id != browser.id
                    || tab.id.is_empty()
                    || tab.target_id.is_empty()
                    || !tabs.insert(&tab.id)
                    || !targets.insert(&tab.target_id)
                {
                    return Err(BrowserIdleRetirementStoreError::InvalidRecord);
                }
            }
        }
        Ok(())
    }
    pub fn matches_baseline(&self, state: &BrowserSessionState) -> Result<()> {
        self.validate()?;
        // Kernel custody is joined separately by the durable owner. The session
        // projection does not contain it and cannot manufacture that evidence.
        let mut projection = self.clone();
        for scope in &mut projection.scopes {
            scope.process_identity = None;
        }
        if Self::new(
            &self.id,
            self.provider.clone(),
            state,
            &self
                .scopes
                .iter()
                .map(|scope| scope.browser.id.clone())
                .collect::<Vec<_>>(),
        )? != projection
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BrowserIdleRetirementEffect {
    CloseTab {
        browser_id: String,
        tab_id: String,
        target_id: String,
    },
    CloseBrowser {
        browser_id: String,
    },
}
impl BrowserIdleRetirementEffect {
    fn key(&self) -> String {
        match self {
            Self::CloseTab { tab_id, .. } => format!("tab:{tab_id}"),
            Self::CloseBrowser { browser_id } => format!("browser:{browser_id}"),
        }
    }
    pub fn browser_id(&self) -> &str {
        match self {
            Self::CloseTab { browser_id, .. } | Self::CloseBrowser { browser_id } => browser_id,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attempt {
    effect: BrowserIdleRetirementEffect,
    settled: bool,
    #[serde(default, skip_serializing_if = "zero_browser_close_deferrals")]
    browser_close_deferrals: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retryable: bool,
}

fn zero_browser_close_deferrals(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserIdleRetirementEffectAdmission {
    New,
    PendingReadback,
    AlreadySettled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserIdleRetirementRecord {
    pub intent: BrowserIdleRetirementIntent,
    preparation_started: bool,
    deferred: bool,
    pub prepared: Option<RemoteViewIdleRetirementReceipt>,
    effects: Vec<Attempt>,
    pub published_state_digest: Option<String>,
    pub completed: Option<RemoteViewIdleRetirementReceipt>,
    /// Explicit human handoff superseded idle closure while the original lived.
    /// Physical attempt outcomes remain unchanged and must never be replayed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retained_live: bool,
}
impl BrowserIdleRetirementRecord {
    pub fn new(intent: BrowserIdleRetirementIntent) -> Result<Self> {
        intent.validate()?;
        Ok(Self {
            intent,
            preparation_started: false,
            deferred: false,
            prepared: None,
            effects: vec![],
            published_state_digest: None,
            completed: None,
            retained_live: false,
        })
    }
    /// An admitted dispatch with an unknown or confirmed result prevents
    /// reconciliation as a no-effect preparation.
    pub fn has_effect_attempts(&self) -> bool {
        self.effects.iter().any(|attempt| !attempt.retryable)
    }
    /// An admitted effect can race exact expiry only when it affects that
    /// target or its containing browser. A prepared assignment alone cannot.
    pub(crate) fn has_conflicting_tab_effect(&self, browser_id: &str, tab_id: &str) -> bool {
        !self.is_terminal()
            && !self.retained_live
            && self
                .effects
                .iter()
                .filter(|attempt| !attempt.retryable)
                .any(|attempt| match &attempt.effect {
                    BrowserIdleRetirementEffect::CloseBrowser { browser_id: id } => {
                        id == browser_id
                    }
                    BrowserIdleRetirementEffect::CloseTab {
                        browser_id: id,
                        tab_id: target,
                        ..
                    } => id == browser_id && target == tab_id,
                })
    }

    pub fn preparation_started(&self) -> bool {
        self.preparation_started
    }

    /// Recorded settlement is evidence, not physical close authority.
    pub fn has_settled_browser_close(&self, browser_id: &str) -> bool {
        self.effects.iter().any(|attempt| attempt.settled
            && matches!(&attempt.effect, BrowserIdleRetirementEffect::CloseBrowser { browser_id: id }
                if id == browser_id))
    }

    pub fn is_terminal(&self) -> bool {
        self.deferred || self.completed.is_some()
    }

    /// Native completion acknowledges the owner's resolved retirement intent.
    /// Explicit live retention resolves that intent without acknowledging the
    /// original physical close. Its unconfirmed attempt remains immutable.
    pub fn has_owner_resolution(&self) -> bool {
        self.validate().is_ok()
            && self.published_state_digest.is_some()
            && (self.retained_live
                || self
                    .effects
                    .iter()
                    .all(|attempt| attempt.settled || attempt.retryable))
    }

    pub fn live_handoff_scope(&self) -> Option<&BrowserIdleRetirementScope> {
        let [scope] = self.intent.scopes.as_slice() else {
            return None;
        };
        let [attempt] = self.effects.as_slice() else {
            return None;
        };
        (scope.browser.cdp_endpoint.is_empty() && scope.process_identity.is_some()
            && matches!(&attempt.effect, BrowserIdleRetirementEffect::CloseBrowser { browser_id } if *browser_id == scope.browser.id)
            && !attempt.settled && !self.is_terminal()
            && !self.retained_live && self.published_state_digest.is_none())
            .then_some(scope)
    }

    /// Caller holds automatic-effect exclusion and has freshly verified the
    /// original alive. This preserves, rather than settles, its close attempt.
    pub fn retain_live_for_handoff(&mut self) -> Result<()> {
        self.validate()?;
        if self.live_handoff_scope().is_none() {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        self.retained_live = true;
        Ok(())
    }

    /// Publication and exact native completion may acknowledge this cached
    /// record, but cannot change its intent, preparation or effect settlement.
    pub(crate) fn acknowledges_completed_publication(&self, completed: &Self) -> bool {
        if completed.completed.is_none()
            || completed.published_state_digest.is_none()
            || completed.validate().is_err()
            || self
                .published_state_digest
                .as_ref()
                .is_some_and(|digest| completed.published_state_digest.as_ref() != Some(digest))
            || self
                .completed
                .as_ref()
                .is_some_and(|receipt| completed.completed.as_ref() != Some(receipt))
        {
            return false;
        }
        let mut published = self.clone();
        published.published_state_digest = completed.published_state_digest.clone();
        published.completed = completed.completed.clone();
        published == *completed
    }

    pub fn validate(&self) -> Result<()> {
        self.intent.validate()?;
        let invalid = BrowserIdleRetirementStoreError::InvalidRecord;
        if self.retained_live {
            let mut before = self.clone();
            before.retained_live = false;
            before.published_state_digest = None;
            before.completed = None;
            if before.live_handoff_scope().is_none() || self.prepared.is_none() {
                return Err(invalid);
            }
        }
        if self.deferred
            && (!self.preparation_started
                || self.prepared.is_some()
                || !self.effects.is_empty()
                || self.published_state_digest.is_some()
                || self.completed.is_some())
        {
            return Err(invalid);
        }
        if let Some(prepared) = &self.prepared {
            if !self.preparation_started {
                return Err(invalid);
            }
            prepared
                .validate(
                    &self.intent.provider,
                    RemoteViewIdleRetirementReceiptState::Prepared,
                )
                .map_err(|_| invalid)?;
        } else if !self.effects.is_empty()
            || self.published_state_digest.is_some()
            || self.completed.is_some()
        {
            return Err(invalid);
        }
        let mut keys = BTreeSet::new();
        for attempt in &self.effects {
            self.validate_effect(&attempt.effect)?;
            if (attempt.retryable && (attempt.settled || attempt.browser_close_deferrals == 0))
                || (attempt.browser_close_deferrals > 0
                    && !matches!(
                        attempt.effect,
                        BrowserIdleRetirementEffect::CloseBrowser { .. }
                    ))
            {
                return Err(invalid);
            }
            if !keys.insert(attempt.effect.key()) {
                return Err(invalid);
            }
        }
        if self
            .published_state_digest
            .as_ref()
            .is_some_and(|value| !digest(value))
            || (self.published_state_digest.is_some()
                && !self.retained_live
                && self
                    .effects
                    .iter()
                    .any(|effect| !effect.settled && !effect.retryable))
        {
            return Err(invalid);
        }
        if let Some(completed) = &self.completed {
            if self.published_state_digest.is_none() {
                return Err(invalid);
            }
            completed
                .validate(
                    &self.intent.provider,
                    RemoteViewIdleRetirementReceiptState::Completed,
                )
                .map_err(|_| invalid)?;
            if Some(&completed.fence) != self.prepared.as_ref().map(|prepared| &prepared.fence) {
                return Err(invalid);
            }
        }
        Ok(())
    }
    fn validate_effect(&self, effect: &BrowserIdleRetirementEffect) -> Result<()> {
        let scope = self
            .intent
            .scopes
            .iter()
            .find(|scope| scope.browser.id == effect.browser_id())
            .ok_or(BrowserIdleRetirementStoreError::InvalidRecord)?;
        if let BrowserIdleRetirementEffect::CloseTab {
            tab_id, target_id, ..
        } = effect
        {
            if !scope
                .tabs
                .iter()
                .any(|tab| tab.id == *tab_id && tab.target_id == *target_id)
            {
                return Err(BrowserIdleRetirementStoreError::InvalidRecord);
            }
        }
        Ok(())
    }
    pub fn begin_preparation(&mut self) -> Result<()> {
        self.validate()?;
        if self.preparation_started {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        self.preparation_started = true;
        Ok(())
    }
    pub fn defer_preparation(&mut self) -> Result<()> {
        self.validate()?;
        if !self.preparation_started || self.prepared.is_some() {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        self.deferred = true;
        Ok(())
    }
    pub fn record_prepared(&mut self, prepared: RemoteViewIdleRetirementReceipt) -> Result<()> {
        self.validate()?;
        if !self.preparation_started
            || self.deferred
            || self.prepared.as_ref().is_some_and(|old| *old != prepared)
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        prepared
            .validate(
                &self.intent.provider,
                RemoteViewIdleRetirementReceiptState::Prepared,
            )
            .map_err(|_| BrowserIdleRetirementStoreError::InvalidRecord)?;
        self.prepared = Some(prepared);
        Ok(())
    }
    pub fn begin_effect(
        &mut self,
        effect: BrowserIdleRetirementEffect,
    ) -> Result<BrowserIdleRetirementEffectAdmission> {
        self.validate()?;
        self.validate_effect(&effect)?;
        if self.prepared.is_none()
            || self.published_state_digest.is_some()
            || self.is_terminal()
            || self.retained_live
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        if let Some(old) = self
            .effects
            .iter_mut()
            .find(|old| old.effect.key() == effect.key())
        {
            if old.effect != effect {
                return Err(BrowserIdleRetirementStoreError::Conflict);
            }
            if old.retryable {
                old.retryable = false;
                return Ok(BrowserIdleRetirementEffectAdmission::New);
            }
            return Ok(if old.settled {
                BrowserIdleRetirementEffectAdmission::AlreadySettled
            } else {
                BrowserIdleRetirementEffectAdmission::PendingReadback
            });
        }
        self.effects.push(Attempt {
            effect,
            settled: false,
            browser_close_deferrals: 0,
            retryable: false,
        });
        Ok(BrowserIdleRetirementEffectAdmission::New)
    }
    /// The original owner rejected the occupancy preflight before sending
    /// Browser.close. Retain the admission history and permit a qualified retry.
    pub(crate) fn defer_unattempted_browser_close(
        &mut self,
        effect: &BrowserIdleRetirementEffect,
    ) -> Result<()> {
        self.validate()?;
        if !matches!(effect, BrowserIdleRetirementEffect::CloseBrowser { .. })
            || self.is_terminal()
            || self.published_state_digest.is_some()
            || self.retained_live
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        let attempt = self
            .effects
            .iter_mut()
            .find(|attempt| &attempt.effect == effect && !attempt.settled && !attempt.retryable)
            .ok_or(BrowserIdleRetirementStoreError::Conflict)?;
        attempt.browser_close_deferrals = attempt
            .browser_close_deferrals
            .checked_add(1)
            .ok_or(BrowserIdleRetirementStoreError::Conflict)?;
        attempt.retryable = true;
        Ok(())
    }

    pub fn settle_effect(&mut self, effect: &BrowserIdleRetirementEffect) -> Result<()> {
        self.validate()?;
        if self.published_state_digest.is_some() || self.retained_live {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        let attempt = self
            .effects
            .iter_mut()
            .find(|old| old.effect == *effect)
            .ok_or(BrowserIdleRetirementStoreError::Conflict)?;
        if attempt.retryable {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        attempt.settled = true;
        Ok(())
    }
    /// Used only by the SQLite publisher in the same transaction as session
    /// state. Generic record updates must reject this transition.
    pub fn record_publication(&mut self, state: &BrowserSessionState) -> Result<()> {
        self.validate()?;
        if self.prepared.is_none()
            || self.is_terminal()
            || (!self.retained_live
                && self
                    .effects
                    .iter()
                    .any(|effect| !effect.settled && !effect.retryable))
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        for scope in &self.intent.scopes {
            if self.retained_live
                && (state.idle_closed_browsers.contains_key(&scope.browser.id)
                    || state.browsers.get(&scope.browser.id) != Some(&scope.browser))
            {
                return Err(BrowserIdleRetirementStoreError::Conflict);
            }
            let browser_closed = self.has_settled_browser_close(&scope.browser.id);
            match state.browsers.get(&scope.browser.id) {
                Some(browser)
                    if browser.id != scope.browser.id
                        || browser.pid != scope.browser.pid
                        || browser.cdp_endpoint != scope.browser.cdp_endpoint
                        || browser.profile_id != scope.browser.profile_id
                        || browser.desktop != scope.browser.desktop =>
                {
                    return Err(BrowserIdleRetirementStoreError::Conflict)
                }
                None if !browser_closed => return Err(BrowserIdleRetirementStoreError::Conflict),
                _ => (),
            }
            for tab in &scope.tabs {
                let tab_closed = browser_closed || self.effects.iter().any(|attempt| attempt.settled
                    && matches!(&attempt.effect, BrowserIdleRetirementEffect::CloseTab { tab_id, .. }
                        if *tab_id == tab.id));
                match state.tabs.get(&tab.id) {
                    Some(current) if current != tab => {
                        return Err(BrowserIdleRetirementStoreError::Conflict)
                    }
                    None if !tab_closed => return Err(BrowserIdleRetirementStoreError::Conflict),
                    _ => (),
                }
            }
        }
        for attempt in self.effects.iter().filter(|_| !self.retained_live) {
            if attempt.retryable {
                if state
                    .idle_closed_browsers
                    .contains_key(attempt.effect.browser_id())
                {
                    return Err(BrowserIdleRetirementStoreError::Conflict);
                }
                continue;
            }
            if match &attempt.effect {
                BrowserIdleRetirementEffect::CloseTab { tab_id, .. } => {
                    state.tabs.contains_key(tab_id)
                }
                BrowserIdleRetirementEffect::CloseBrowser { browser_id } => {
                    state.browsers.get(browser_id).is_some_and(|browser| {
                        !state.idle_closed_browsers.contains_key(browser_id)
                            || browser.id != *browser_id
                    })
                }
            } {
                return Err(BrowserIdleRetirementStoreError::Conflict);
            }
        }
        let digest = state_digest(state)?;
        if self
            .published_state_digest
            .as_ref()
            .is_some_and(|old| *old != digest)
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        self.published_state_digest = Some(digest);
        Ok(())
    }
    pub fn record_completed(&mut self, completed: RemoteViewIdleRetirementReceipt) -> Result<()> {
        self.validate()?;
        if self.published_state_digest.is_none()
            || self.completed.as_ref().is_some_and(|old| *old != completed)
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        completed
            .validate(
                &self.intent.provider,
                RemoteViewIdleRetirementReceiptState::Completed,
            )
            .map_err(|_| BrowserIdleRetirementStoreError::InvalidRecord)?;
        if Some(&completed.fence) != self.prepared.as_ref().map(|old| &old.fence) {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        self.completed = Some(completed);
        Ok(())
    }
    /// A CAS can persist one monotonic step. Publication has its own atomic
    /// session-state boundary and cannot be forged through a generic update.
    pub fn validate_successor(&self, next: &Self) -> Result<()> {
        self.validate()?;
        next.validate()?;
        if self.intent != next.intent || self.published_state_digest != next.published_state_digest
        {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        if self == next {
            return Ok(());
        }
        let mut candidate = self.clone();
        if !self.retained_live && next.retained_live {
            candidate.retain_live_for_handoff()?;
        } else if !self.preparation_started && next.preparation_started {
            candidate.begin_preparation()?;
        } else if !self.deferred && next.deferred {
            candidate.defer_preparation()?;
        } else if self.prepared.is_none() && next.prepared.is_some() {
            candidate.record_prepared(next.prepared.clone().unwrap())?;
        } else if next.effects.len() == self.effects.len() + 1 {
            candidate.begin_effect(next.effects.last().unwrap().effect.clone())?;
        } else if next.effects.len() == self.effects.len() {
            let changed = self
                .effects
                .iter()
                .zip(&next.effects)
                .filter(|(a, b)| a != b)
                .collect::<Vec<_>>();
            if let [(old, new)] = changed.as_slice() {
                if old.effect == new.effect && !old.settled {
                    if new.settled && !old.retryable {
                        candidate.settle_effect(&old.effect)?;
                    } else if new.retryable && !old.retryable {
                        candidate.defer_unattempted_browser_close(&old.effect)?;
                    } else if old.retryable && !new.retryable {
                        candidate.begin_effect(old.effect.clone())?;
                    }
                }
            } else if self.completed.is_none() && next.completed.is_some() {
                candidate.record_completed(next.completed.clone().unwrap())?;
            }
        }
        if candidate != *next {
            return Err(BrowserIdleRetirementStoreError::Conflict);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BrowserIdleRetirementAdmission {
    New,
    Existing(Box<BrowserIdleRetirementRecord>),
}
/// Passive veto on automatic retirement, not command replay or close authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserActivityRecord {
    pub id: String,
    pub browser: ManagedBrowserInstance,
    pub acknowledged: bool,
    /// Immutable original evidence joined from published launch custody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_identity: Option<RecordedProcessIdentity>,
    /// Resource settlement does not settle or replay the unknown command.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub original_ended: bool,
}

pub struct BrowserOperationCustody {
    pub activities: Vec<BrowserActivityRecord>,
    pub retirements: Vec<BrowserIdleRetirementRecord>,
}

pub trait BrowserIdleRetirementCustodyStore {
    /// Read both collections from the same snapshot when the backend stores them together.
    fn browser_operation_custody(
        &mut self,
    ) -> std::result::Result<BrowserOperationCustody, &'static str> {
        Ok(BrowserOperationCustody {
            activities: self
                .browser_activity_records()
                .map_err(|_| "browser_session_activity_readback_unavailable")?,
            retirements: self
                .idle_retirement_records()
                .map_err(|_| "browser_session_idle_custody_unavailable")?,
        })
    }

    /// An ordinary operation needs only its profile. Backends that cannot
    /// narrow the read may return the full snapshot for caller-side filtering.
    fn profile_operation_custody(
        &mut self,
        _profile: &str,
    ) -> std::result::Result<BrowserOperationCustody, &'static str> {
        self.browser_operation_custody()
    }

    /// Stores without activity admission cannot have activity obligations.
    fn browser_activity_records(&mut self) -> Result<Vec<BrowserActivityRecord>> {
        Ok(Vec::new())
    }
    /// CAS acknowledgement of positive original-process-ended readback only.
    fn settle_browser_activity_resource(&mut self, _record: &BrowserActivityRecord) -> Result<()> {
        Err(BrowserIdleRetirementStoreError::Unavailable)
    }

    /// Reserve the exact published root before entering a physical command.
    fn admit_browser_activity(
        &mut self,
        _id: &str,
        _browser: &ManagedBrowserInstance,
        _expected: &BrowserSessionState,
    ) -> Result<()> {
        Err(BrowserIdleRetirementStoreError::Unavailable)
    }
    /// Acknowledgement alone does not release the retirement veto.
    fn acknowledge_browser_activity(&mut self, _id: &str) -> Result<()> {
        Err(BrowserIdleRetirementStoreError::Unavailable)
    }

    fn idle_retirement_records(&mut self) -> Result<Vec<BrowserIdleRetirementRecord>>;
    fn claim_idle_retirement(
        &mut self,
        intent: &BrowserIdleRetirementIntent,
        expected: &BrowserSessionState,
    ) -> Result<BrowserIdleRetirementAdmission>;
    fn update_idle_retirement(
        &mut self,
        previous: &BrowserIdleRetirementRecord,
        next: &BrowserIdleRetirementRecord,
    ) -> Result<()>;
    /// Return the current record and whether this transaction admitted its
    /// first native preparation attempt. False requires original readback.
    fn admit_idle_retirement_preparation(
        &mut self,
        _intent: &BrowserIdleRetirementIntent,
    ) -> Result<(BrowserIdleRetirementRecord, bool)> {
        Err(BrowserIdleRetirementStoreError::Unavailable)
    }
    /// Admit a physical attempt from the current durable record in one writer
    /// transaction. A replay returns PendingReadback or AlreadySettled; generic
    /// record CAS acknowledgements never grant fresh effect admission.
    fn admit_idle_retirement_effect(
        &mut self,
        _intent: &BrowserIdleRetirementIntent,
        _effect: BrowserIdleRetirementEffect,
    ) -> Result<(
        BrowserIdleRetirementRecord,
        BrowserIdleRetirementEffectAdmission,
    )> {
        Err(BrowserIdleRetirementStoreError::Unavailable)
    }
    fn publish_idle_retirement_state(
        &mut self,
        expected: &BrowserSessionState,
        state: &BrowserSessionState,
        ids: &[String],
    ) -> Result<()>;
}
