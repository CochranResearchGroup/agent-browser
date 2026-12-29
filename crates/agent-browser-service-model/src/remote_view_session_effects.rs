//! Ordinary session effects joined to durable Remote View process admission.
use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};

// Retain the existing operation code and effect boundary. A retryable
// observation after focus never authorizes replay of the focus operation.
fn assignment_read_error(code: &'static str, error: RemoteViewApplicationAdapterError) -> String {
    match error {
        RemoteViewApplicationAdapterError::Transport(
            RemoteViewApplicationTransportError::OwnerFailure {
                status: 400,
                cause: cause @ ("viewer_mapping_pending" | "verification_overdue"),
            },
        ) => format!("{code}:{cause}"),
        _ => code.into(),
    }
}

struct IdleRetirementGuard {
    _local: Box<dyn BrowserIdleRetirementGuard>,
    _scope: Arc<()>,
}
impl BrowserIdleRetirementGuard for IdleRetirementGuard {}

/// Composes existing browser effects with public consumer transport and process
/// custody. Assignments are transient provider context, not a reservation ledger.
/// Current browser observations qualify ordinary reuse independently of launch
/// history. Interrupted observed publication joins the ordinary atomic commit.
/// Durable admission still deduplicates new process effects.
pub struct RemoteViewSessionEffects<E, T, S> {
    effects: E,
    adapter: RemoteViewApplicationAdapter<T>,
    store: S,
    assignments: BTreeMap<String, RemoteViewAssignmentRecord>,
    pool: Option<RemoteViewSessionPool>,
    next_intent_id: fn() -> String,
    expected: Option<BrowserSessionState>,
    retained_observation: Option<ManagedBrowserInstance>,
    pending: Option<(BrowserLaunchIntent, bool)>,
    view_clock: Option<fn() -> u64>,
    retirements: BTreeMap<String, BrowserIdleRetirementRecord>,
    active_retirements: BTreeMap<String, Weak<()>>,
    operation_retirements: BTreeSet<String>,
    idle_retirement_holds: Vec<crate::BrowserRetentionHold>,
    activities: BTreeSet<String>,
}

impl<
        E,
        T: RemoteViewApplicationTransport,
        S: BrowserLaunchCustodyStore + BrowserIdleRetirementCustodyStore,
    > RemoteViewSessionEffects<E, T, S>
{
    pub fn new(
        effects: E,
        adapter: RemoteViewApplicationAdapter<T>,
        store: S,
        assignments: Vec<RemoteViewAssignmentRecord>,
        next_intent_id: fn() -> String,
    ) -> Result<Self, String> {
        let mut by_desktop = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for assignment in assignments {
            let qualification = BrowserLaunchIntent {
                intent_id: "11111111-1111-1111-1111-111111111111".into(),
                profile_id: "assignment-validation".into(),
                assignment: assignment.clone(),
            };
            if qualification.validate().is_err()
                || !ids.insert(assignment.assignment_id.clone())
                || by_desktop
                    .insert(assignment.desktop_id.clone(), assignment)
                    .is_some()
            {
                return Err("remote_view_session_assignment_invalid".into());
            }
        }
        Ok(Self {
            effects,
            adapter,
            store,
            assignments: by_desktop,
            pool: None,
            next_intent_id,
            expected: None,
            retained_observation: None,
            pending: None,
            view_clock: None,
            retirements: BTreeMap::new(),
            active_retirements: BTreeMap::new(),
            operation_retirements: BTreeSet::new(),
            idle_retirement_holds: Vec::new(),
            activities: BTreeSet::new(),
        })
    }
    /// Configure demand-driven capacity. This performs no provider request.
    pub fn with_pool(mut self, pool: RemoteViewSessionPool) -> Result<Self, String> {
        if pool.name.is_empty() || pool.desired_desktops == 0 {
            return Err("remote_view_session_pool_invalid".into());
        }
        self.pool = Some(pool);
        Ok(self)
    }

    /// Supply a runtime clock sampled after provider transport returns. Tests
    /// without a runtime clock retain their explicit logical timestamp.
    pub fn with_view_clock(mut self, clock: fn() -> u64) -> Self {
        self.view_clock = Some(clock);
        self
    }

    fn with_browser_activity<R>(
        &mut self,
        browser: &ManagedBrowserInstance,
        effect: impl FnOnce(&mut E) -> Result<R, String>,
    ) -> Result<R, String> {
        self.require_clear_profile_custody(&browser.profile_id)?;
        // Unpublished new roots already have exclusive launch custody. Their
        // initial target work is published atomically with that launch.
        if self
            .pending
            .as_ref()
            .is_some_and(|(intent, _)| intent.profile_id == browser.profile_id)
        {
            return effect(&mut self.effects);
        }
        let expected = self
            .expected
            .as_ref()
            .ok_or("browser_session_activity_unavailable")?;
        let id = (self.next_intent_id)();
        self.store
            .admit_browser_activity(&id, browser, expected)
            .map_err(|error| {
                let cause = match error {
                    BrowserIdleRetirementStoreError::ActivityAdmission(cause) => match cause {
                        BrowserActivityAdmissionConflict::ExpectedIdentityChanged => "expected_identity_stale",
                        BrowserActivityAdmissionConflict::CurrentIdentityChanged => "current_identity_changed",
                        BrowserActivityAdmissionConflict::CurrentBrowserMissing => "current_browser_missing",
                        BrowserActivityAdmissionConflict::CurrentProcessChanged => "current_process_changed",
                        BrowserActivityAdmissionConflict::CurrentEndpointChanged => "current_endpoint_changed",
                        BrowserActivityAdmissionConflict::CurrentProfileChanged => "current_profile_changed",
                        BrowserActivityAdmissionConflict::CurrentDesktopChanged => "current_desktop_changed",
                        BrowserActivityAdmissionConflict::BrowserRetired => "browser_retired",
                        BrowserActivityAdmissionConflict::RequestAlreadyRecorded => "original_activity_recorded",
                        BrowserActivityAdmissionConflict::RetirementActive => "retirement_in_progress",
                    },
                    BrowserIdleRetirementStoreError::Unavailable => "evidence_unavailable",
                    BrowserIdleRetirementStoreError::InvalidRecord => "evidence_invalid",
                    BrowserIdleRetirementStoreError::ActivityActive => "activity_active",
                    BrowserIdleRetirementStoreError::Conflict => "current_conflict_unclassified",
                };
                format!("browser_session_activity_admission_conflict:{cause}: browser={} profile={}; inspect exact-task browser_reconnect status and task_briefing, then reconnect to freshly probe the original target; retain original uncertain operations without replay", browser.id, browser.profile_id)
            })?;
        // Unknown effects retain the durable veto and are never replayed here.
        let result = effect(&mut self.effects)?;
        self.store
            .acknowledge_browser_activity(&id)
            .map_err(|_| "browser_session_activity_readback_required")?;
        self.activities.insert(id);
        Ok(result)
    }

    fn require_clear_profile_custody(&mut self, profile_id: &str) -> Result<(), String> {
        if self
            .store
            .idle_retirement_records()
            .map_err(|_| "browser_session_idle_custody_unavailable")?
            .iter()
            .any(|record| {
                !record.is_terminal()
                    && record
                        .intent
                        .scopes
                        .iter()
                        .any(|scope| scope.browser.profile_id == profile_id)
            })
        {
            return Err("browser_session_idle_readback_required".into());
        }
        // Historical launch observations do not veto an ordinary operation on
        // a currently verified live browser. New process effects still use
        // durable launch admission; current retirement fences remain above.
        Ok(())
    }
    fn update_retirement(
        &mut self,
        previous: &BrowserIdleRetirementRecord,
        next: BrowserIdleRetirementRecord,
    ) -> Result<(), String> {
        self.store
            .update_idle_retirement(previous, &next)
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        self.retirements.insert(next.intent.id.clone(), next);
        Ok(())
    }

    fn qualify_idle_viewers(
        &mut self,
        browsers: &[ManagedBrowserInstance],
        acquire_guard: impl FnOnce(
            &mut E,
        )
            -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String>,
    ) -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String>
    where
        E: BrowserSessionEffects,
    {
        self.idle_retirement_holds.clear();
        if self.pool.is_none() || browsers.is_empty() {
            return acquire_guard(&mut self.effects);
        }
        let expected = self
            .expected
            .clone()
            .ok_or("browser_session_idle_custody_unavailable")?;
        let mut selected = Vec::new();
        for browser in browsers {
            if self.borrows_browser_without_native_desktop(browser) {
                continue;
            }
            let baseline = expected
                .browsers
                .get(&browser.id)
                .ok_or("browser_session_idle_custody_unavailable")?;
            if baseline.pid != browser.pid
                || baseline.cdp_endpoint != browser.cdp_endpoint
                || baseline.profile_id != browser.profile_id
                || baseline.desktop != browser.desktop
            {
                return Err("browser_session_idle_custody_identity_changed".into());
            }
            if expected.idle_closed_browsers.contains_key(&baseline.id) {
                continue;
            }
            selected.push(baseline.clone());
        }
        let selected_assignments = self
            .store
            .published_launch_assignments(&selected)
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        if selected_assignments.len() != selected.len()
            || selected
                .iter()
                .any(|browser| !selected_assignments.contains_key(&browser.id))
        {
            return Err("browser_session_idle_custody_unavailable".into());
        }
        let groups = selected_assignments
            .into_values()
            .map(|assignment| (assignment.assignment_id.clone(), assignment))
            .collect::<BTreeMap<_, _>>();
        // Qualify all new groups before any claim or provider mutation. A
        // deterministic legacy deferral must not leave an earlier group fenced.
        // Existing operations retain their exact immutable readback obligation.
        let mut original_identities = BTreeMap::new();
        let mut assignment_browser_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // Read each relevant peer once in a fresh custody snapshot. Repeated
        // per-field aggregate loads otherwise amplify maintenance lock time.
        // Existing operations keep their immutable journal readback path.
        let peers = expected
            .browsers
            .values()
            .filter(|browser| {
                !expected.idle_closed_browsers.contains_key(&browser.id)
                    && groups.values().any(|assignment| {
                        !self.retirements.values().any(|record| {
                            !record.is_terminal()
                                && record.intent.provider.assignment == *assignment
                        }) && browser.desktop.as_ref().is_some_and(|desktop| {
                            desktop.desktop_id == assignment.desktop_id
                                && desktop.generation == assignment.generation
                        })
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        let peer_custody = self
            .store
            .published_launch_custody(&peers)
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        if peer_custody.len() != peers.len()
            || peers
                .iter()
                .any(|browser| !peer_custody.contains_key(&browser.id))
        {
            return Err("browser_session_idle_custody_unavailable".into());
        }
        for assignment in groups.values() {
            if self.retirements.values().any(|record| {
                !record.is_terminal() && record.intent.provider.assignment == *assignment
            }) {
                continue;
            }
            for browser in expected.browsers.values().filter(|browser| {
                !expected.idle_closed_browsers.contains_key(&browser.id)
                    && browser.desktop.as_ref().is_some_and(|desktop| {
                        desktop.desktop_id == assignment.desktop_id
                            && desktop.generation == assignment.generation
                    })
            }) {
                let custody = peer_custody
                    .get(&browser.id)
                    .ok_or("browser_session_idle_custody_unavailable")?;
                let Some(identity) = custody.process_identity.clone() else {
                    return Err("browser_session_idle_original_identity_missing".into());
                };
                if custody.assignment != *assignment {
                    // A desktop can be allocated again within one lifecycle generation.
                    // Exclude earlier allocation history only after original-process
                    // readback proves it ended. Live or uncertain peers still veto.
                    let scope = BrowserIdleRetirementScope {
                        browser: browser.clone(),
                        process_identity: Some(identity),
                        tabs: Vec::new(),
                    };
                    if self.effects.observe_idle_retirement_effect(&scope, None) != Ok(true) {
                        return Err("browser_session_idle_previous_assignment_unresolved".into());
                    }
                    continue;
                }
                assignment_browser_ids
                    .entry(assignment.assignment_id.clone())
                    .or_default()
                    .push(browser.id.clone());
                original_identities.insert(browser.id.clone(), identity);
            }
        }
        // Provider reads can wait on network or its own desktop census. They
        // grant no effect authority and must not exclude foreground Service
        // State requests. Recheck current local authority after those reads;
        // native prepare still CAS-checks the captured viewer/revision fence.
        let mut observations = BTreeMap::new();
        for assignment in groups.values() {
            if self.retirements.values().any(|record| {
                !record.is_terminal() && record.intent.provider.assignment == *assignment
            }) {
                continue;
            }
            let idle = self
                .adapter
                .observe_idle(assignment)
                .map_err(|_| "browser_session_idle_viewer_observation_unavailable")?;
            if idle.viewer_active {
                return Ok(None);
            }
            let admission = self
                .adapter
                .read_idle_retirement(assignment)
                .map_err(|_| "browser_session_idle_readback_required")?;
            observations.insert(assignment.assignment_id.clone(), (idle, admission));
        }
        let Some(guard) = acquire_guard(&mut self.effects)? else {
            return Ok(None);
        };
        for assignment in groups.into_values() {
            let existing = self
                .retirements
                .values()
                .find(|record| {
                    !record.is_terminal() && record.intent.provider.assignment == assignment
                })
                .cloned();
            let mut record = if let Some(record) = existing {
                if record.published_state_digest.is_some() {
                    return Err("browser_session_idle_readback_required".into());
                }
                record
            } else {
                let (idle, admission) = observations
                    .remove(&assignment.assignment_id)
                    .ok_or("browser_session_idle_readback_required")?;
                let id = (self.next_intent_id)();
                let provider =
                    RemoteViewIdleRetirementIntent::new(&assignment, &idle, &admission, &id)
                        .map_err(|_| "browser_session_idle_readback_required")?;
                // Freeze every published peer on this assignment once. Sequential
                // tab/session closes reuse one native operation and slot revision.
                let ids = assignment_browser_ids
                    .remove(&assignment.assignment_id)
                    .ok_or("browser_session_idle_custody_unavailable")?;
                let mut intent = BrowserIdleRetirementIntent::new(&id, provider, &expected, &ids)
                    .map_err(|_| "browser_session_idle_custody_unavailable")?;
                for scope in &mut intent.scopes {
                    scope.process_identity = Some(
                        original_identities
                            .get(&scope.browser.id)
                            .cloned()
                            .ok_or("browser_session_idle_custody_unavailable")?,
                    );
                }
                match self.store.claim_idle_retirement(&intent, &expected) {
                    Ok(BrowserIdleRetirementAdmission::New) => {
                        BrowserIdleRetirementRecord::new(intent)
                            .map_err(|_| "browser_session_idle_custody_unavailable")?
                    }
                    Ok(BrowserIdleRetirementAdmission::Existing(record)) => *record,
                    Err(BrowserIdleRetirementStoreError::ActivityActive) => {
                        if let Ok(activities) = self.store.browser_activity_records() {
                            for activity in activities.into_iter().filter(|activity| {
                                !activity.original_ended
                                    && intent.scopes.iter().any(|scope| {
                                        scope.browser.profile_id == activity.browser.profile_id
                                    })
                            }) {
                                for browser in browsers {
                                    let mut hold = crate::BrowserRetentionHold::browser(
                                        browser,
                                        "browser_session_idle_assignment_activity_active",
                                        "Let the active browser operation finish or reconcile it through its owner.",
                                    );
                                    hold.target_id = activity.browser.id.clone();
                                    hold.evidence_id = Some(activity.id.clone());
                                    self.idle_retirement_holds.push(hold);
                                }
                            }
                        }
                        return Ok(None);
                    }
                    Err(_) => return Err("browser_session_idle_readback_required".into()),
                }
            };
            self.operation_retirements.insert(record.intent.id.clone());
            let (current, new_preparation) = self
                .store
                .admit_idle_retirement_preparation(&record.intent)
                .map_err(|_| "browser_session_idle_readback_required")?;
            record = current;
            self.retirements
                .insert(record.intent.id.clone(), record.clone());
            if new_preparation {
                match self
                    .adapter
                    .prepare_idle_retirement(&record.intent.provider)
                {
                    Ok(prepared) => {
                        let previous = record.clone();
                        record
                            .record_prepared(prepared)
                            .map_err(|_| "browser_session_idle_readback_required")?;
                        self.update_retirement(&previous, record.clone())?;
                    }
                    Err(RemoteViewApplicationAdapterError::Transport(
                        RemoteViewApplicationTransportError::IdleRetirementDeferred,
                    )) => {
                        let previous = record.clone();
                        record
                            .defer_preparation()
                            .map_err(|_| "browser_session_idle_readback_required")?;
                        self.update_retirement(&previous, record)?;
                        return Ok(None);
                    }
                    Err(_) => return Err("browser_session_idle_readback_required".into()),
                }
            } else {
                let prepared = self
                    .adapter
                    .reconcile_idle_retirement(&record.intent.provider, record.prepared.as_ref())
                    .map_err(|_| "browser_session_idle_readback_required")?;
                if prepared.state != RemoteViewIdleRetirementReceiptState::Prepared {
                    return Err("browser_session_idle_readback_required".into());
                }
                if record.prepared.is_none() {
                    let previous = record.clone();
                    record
                        .record_prepared(prepared)
                        .map_err(|_| "browser_session_idle_readback_required")?;
                    self.update_retirement(&previous, record.clone())?;
                }
            }
            self.retirements.insert(record.intent.id.clone(), record);
        }
        let scope = Arc::new(());
        for browser in browsers {
            self.active_retirements
                .insert(browser.id.clone(), Arc::downgrade(&scope));
        }
        Ok(Some(Box::new(IdleRetirementGuard {
            _local: guard,
            _scope: scope,
        })))
    }

    /// Borrowed task tabs do not grant ownership of their browser process or
    /// a Native assignment. Their retirement still requires local activity
    /// exclusion, and the manager preserves the shared browser and peer tabs.
    /// Logical session membership changes during retirement; frozen physical
    /// browser identity remains the custody boundary throughout that pass.
    fn borrows_browser_without_native_desktop(&self, browser: &ManagedBrowserInstance) -> bool {
        browser.desktop.is_none()
            && self.expected.as_ref().is_some_and(|expected| {
                expected.shared_browser_ids.contains(&browser.id)
                    && expected.browsers.get(&browser.id).is_some_and(|baseline| {
                        baseline.id == browser.id
                            && baseline.profile_id == browser.profile_id
                            && baseline.pid == browser.pid
                            && baseline.cdp_endpoint == browser.cdp_endpoint
                            && baseline.desktop == browser.desktop
                    })
            })
    }

    fn begin_retirement_effect(
        &mut self,
        browser: &ManagedBrowserInstance,
        effect: BrowserIdleRetirementEffect,
    ) -> Result<(Option<BrowserIdleRetirementRecord>, bool), String>
    where
        E: BrowserSessionEffects,
    {
        let Some(record) = self
            .retirements
            .values()
            .find(|record| {
                !record.is_terminal()
                    && record
                        .intent
                        .scopes
                        .iter()
                        .any(|scope| scope.browser.id == browser.id)
            })
            .cloned()
        else {
            return Ok((None, true));
        };
        if self
            .active_retirements
            .get(&browser.id)
            .is_none_or(|guard| guard.upgrade().is_none())
        {
            return Err("browser_session_idle_readback_required".into());
        }
        let scope = record
            .intent
            .scopes
            .iter()
            .find(|scope| scope.browser.id == browser.id)
            .unwrap();
        if scope.browser.pid != browser.pid
            || scope.browser.cdp_endpoint != browser.cdp_endpoint
            || scope.browser.profile_id != browser.profile_id
            || scope.browser.desktop != browser.desktop
        {
            return Err("browser_session_idle_custody_identity_changed".into());
        }
        let (current, admission) = self
            .store
            .admit_idle_retirement_effect(&record.intent, effect.clone())
            .map_err(|_| "browser_session_idle_readback_required")?;
        self.retirements
            .insert(current.intent.id.clone(), current.clone());
        match admission {
            BrowserIdleRetirementEffectAdmission::New => Ok((Some(current), true)),
            BrowserIdleRetirementEffectAdmission::AlreadySettled => Ok((None, false)),
            BrowserIdleRetirementEffectAdmission::PendingReadback => {
                let tab = match &effect {
                    BrowserIdleRetirementEffect::CloseTab { tab_id, .. } => {
                        scope.tabs.iter().find(|tab| tab.id == *tab_id)
                    }
                    BrowserIdleRetirementEffect::CloseBrowser { .. } => None,
                };
                if !self.effects.observe_idle_retirement_effect(scope, tab)? {
                    return Err("browser_session_idle_readback_required".into());
                }
                self.settle_retirement_effect(current, &effect)?;
                Ok((None, false))
            }
        }
    }

    fn settle_retirement_effect(
        &mut self,
        record: BrowserIdleRetirementRecord,
        effect: &BrowserIdleRetirementEffect,
    ) -> Result<(), String> {
        let mut next = record.clone();
        next.settle_effect(effect)
            .map_err(|_| "browser_session_idle_readback_required")?;
        self.update_retirement(&record, next)
    }

    /// Rejoin original Native custody. Startup retains its existing eligibility;
    /// an explicit profile request may additionally publish settled ended scopes.
    fn reconcile_native_retirements(
        &mut self,
        expected: &BrowserSessionState,
        requested_profile: Option<&str>,
        operation_profile: Option<&str>,
    ) -> Result<(), String> {
        // Recover exact native preparation before attempting any new effect.
        // A known prepared operation with no admitted effects can publish an
        // unchanged state atomically. That publication fences a delayed actor's
        // future effect admission before native exclusion is completed.
        let reconcilable = self
            .retirements
            .values()
            .filter(|record| {
                operation_profile.is_none_or(|profile| {
                    record
                        .intent
                        .scopes
                        .iter()
                        .any(|scope| scope.browser.profile_id == profile)
                })
            })
            .filter(|record| match requested_profile {
                Some(profile) => {
                    // A request may finish only its own proven settled scope.
                    // No current browser identity or unresolved effect is bypassed.
                    record
                        .intent
                        .scopes
                        .iter()
                        .all(|scope| scope.browser.profile_id == profile)
                        && record.published_state_digest.is_none()
                        && record.has_effect_attempts()
                        && (**record).clone().record_publication(expected).is_ok()
                }
                None => {
                    record.published_state_digest.is_some()
                        || (record.preparation_started() && !record.has_effect_attempts())
                        || record.retained_live
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        for original in reconcilable {
            let Ok(observed) = self
                .adapter
                .reconcile_idle_retirement(&original.intent.provider, original.prepared.as_ref())
            else {
                continue;
            };
            let mut record = self
                .store
                .idle_retirement_records()
                .map_err(|_| "browser_session_idle_custody_unavailable")?
                .into_iter()
                .find(|record| record.intent == original.intent)
                .ok_or("browser_session_idle_readback_required")?;
            self.retirements
                .insert(record.intent.id.clone(), record.clone());
            if record.is_terminal() {
                continue;
            }
            if record.published_state_digest.is_none() {
                let publishable = if record.has_effect_attempts() {
                    (requested_profile.is_some() || record.retained_live)
                        && record.clone().record_publication(expected).is_ok()
                        && matches!(
                            observed.state,
                            RemoteViewIdleRetirementReceiptState::Prepared
                                | RemoteViewIdleRetirementReceiptState::Completed
                        )
                } else {
                    observed.state == RemoteViewIdleRetirementReceiptState::Prepared
                };
                if !publishable {
                    continue;
                }
                if record.prepared.is_none() {
                    let mut next = record.clone();
                    next.record_prepared(observed.clone())
                        .map_err(|_| "browser_session_idle_readback_required")?;
                    match self.store.update_idle_retirement(&record, &next) {
                        Ok(()) => record = next,
                        Err(BrowserIdleRetirementStoreError::Conflict) => continue,
                        Err(_) => return Err("browser_session_idle_custody_unavailable".into()),
                    }
                }
                match self.store.publish_idle_retirement_state(
                    expected,
                    expected,
                    std::slice::from_ref(&record.intent.id),
                ) {
                    Ok(()) => (),
                    Err(BrowserIdleRetirementStoreError::Conflict) => continue,
                    Err(_) => return Err("browser_session_idle_custody_unavailable".into()),
                }
                record = self
                    .store
                    .idle_retirement_records()
                    .map_err(|_| "browser_session_idle_custody_unavailable")?
                    .into_iter()
                    .find(|current| current.intent == record.intent)
                    .ok_or("browser_session_idle_readback_required")?;
            }
            let completed = if observed.state == RemoteViewIdleRetirementReceiptState::Completed {
                Ok(observed)
            } else {
                self.adapter.complete_idle_retirement(
                    &record.intent.provider,
                    record
                        .prepared
                        .as_ref()
                        .ok_or("browser_session_idle_readback_required")?,
                    record.has_owner_resolution(),
                )
            };
            if let Ok(completed) = completed {
                let mut next = record.clone();
                next.record_completed(completed)
                    .map_err(|_| "browser_session_idle_readback_required")?;
                self.update_retirement(&record, next)?;
            }
        }
        Ok(())
    }

    fn begin_operation_scope(
        &mut self,
        expected: &BrowserSessionState,
        reconcile_native: bool,
        operation_profile: Option<&str>,
    ) -> Result<(), String>
    where
        E: BrowserSessionEffects,
    {
        // A failed earlier operation leaves its observation in the durable
        // journal. It must not poison another task through process-local state.
        // Current profile reconciliation can join that observation again.
        self.pending = None;
        // A lost publication reply can leave IDs from another profile.
        // Resolve those against a complete snapshot before narrowing again.
        let custody = match operation_profile {
            Some(profile) if self.activities.is_empty() => {
                self.store.profile_operation_custody(profile)?
            }
            _ => self.store.browser_operation_custody()?,
        };
        let activities = custody.activities;
        let mut retirements = custody.retirements;
        let mut refresh_after_settlement = false;
        // Only atomic publication removes transient acknowledged rows. A lost
        // reply may leave local IDs after that commit, even with unchanged
        // session JSON. Ended resources likewise keep history, not local vetoes.
        self.activities.retain(|id| {
            activities
                .iter()
                .any(|record| &record.id == id && !record.original_ended)
        });
        // Several interrupted commands can retain the same original process.
        // Share its observation only inside this operation and only for an
        // exactly equal scope. Unknown evidence still retains every obligation;
        // positive original exit settles each durable activity independently.
        let mut observations: Vec<(BrowserIdleRetirementScope, bool)> = Vec::new();
        for activity in activities.into_iter().filter(|activity| {
            !activity.original_ended
                && operation_profile.is_none_or(|profile| activity.browser.profile_id == profile)
        }) {
            let scope = BrowserIdleRetirementScope {
                browser: activity.browser.clone(),
                process_identity: activity.process_identity.clone(),
                tabs: Vec::new(),
            };
            // No target inventory, attachment or effect. Unavailable evidence
            // retains the veto; only positive original exit settles resources.
            let original_ended = match observations.iter().find(|(seen, _)| seen == &scope) {
                Some((_, ended)) => *ended,
                None => {
                    let ended = self.effects.activity_original_ended(&scope);
                    observations.push((scope, ended));
                    ended
                }
            };
            if original_ended {
                refresh_after_settlement = true;
                match self.store.settle_browser_activity_resource(&activity) {
                    Ok(()) | Err(BrowserIdleRetirementStoreError::Conflict) => (),
                    Err(_) => return Err("browser_session_activity_readback_unavailable".into()),
                }
            }
        }
        // A settlement (including a conflicting peer settlement) may race a
        // retirement. Refresh after that write before reconciling native state.
        if refresh_after_settlement {
            retirements = self
                .store
                .idle_retirement_records()
                .map_err(|_| "browser_session_idle_custody_unavailable")?;
        }
        self.retirements = retirements
            .into_iter()
            .filter(|record| !record.is_terminal())
            .map(|record| (record.intent.id.clone(), record))
            .collect();
        if reconcile_native {
            self.reconcile_native_retirements(expected, None, operation_profile)?;
        }
        self.operation_retirements.clear();

        if reconcile_native {
            self.effects.begin_operation(expected)?;
        } else {
            self.effects.begin_borrowed_retirement_operation(expected)?;
        }
        self.expected = Some(expected.clone());
        self.retained_observation = None;
        Ok(())
    }

    fn refresh_manual_native_context(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String>
    where
        E: BrowserSessionEffects + RemoteViewBrowserProcessEffects,
    {
        if !browser.cdp_endpoint.is_empty() || !self.effects.browser_is_live(browser)? {
            return Ok(());
        }
        let desktop = browser
            .desktop
            .as_ref()
            .ok_or("manual_login_native_desktop_missing")?;
        let assignment = self
            .store
            .published_presentation_assignment(browser)
            .map_err(|_| "manual_login_native_assignment_unavailable")?;
        if assignment.desktop_id != desktop.desktop_id
            || assignment.generation != desktop.generation
        {
            return Err("manual_login_native_assignment_changed".into());
        }
        let environment = self
            .adapter
            .launch_environment(&assignment)
            .map_err(|_| "manual_login_native_context_unavailable")?;
        let observation = self
            .adapter
            .observe_assignment(&assignment)
            .map_err(|_| "manual_login_native_context_unavailable")?;
        environment
            .validate_observation(&observation, &assignment)
            .map_err(|_| "manual_login_native_context_changed")?;
        self.effects
            .refresh_native_environment(browser, &assignment, environment, &observation)
            .map_err(|_| "manual_login_native_context_rejected".into())
    }

    fn require_operation(&self) -> Result<(), String> {
        if self.expected.is_none() {
            return Err("remote_view_session_operation_baseline_missing".into());
        }
        if self.retained_observation.is_some() {
            return Err("remote_view_session_observation_scope_only".into());
        }
        Ok(())
    }

    fn require_retained_browser(&self, browser: &ManagedBrowserInstance) -> Result<(), String> {
        if self.retained_observation.as_ref() != Some(browser)
            || self
                .expected
                .as_ref()
                .and_then(|state| state.browsers.get(&browser.id))
                != Some(browser)
        {
            return Err("remote_view_session_observation_target_changed".into());
        }
        Ok(())
    }
}

impl<
        E: BrowserSessionEffects + RemoteViewBrowserProcessEffects,
        T: RemoteViewApplicationTransport,
        S: BrowserLaunchCustodyStore + RemoteViewPoolRequestStore + BrowserIdleRetirementCustodyStore,
    > BrowserSessionEffects for RemoteViewSessionEffects<E, T, S>
{
    fn acquire_handoff_retention_guard(
        &mut self,
    ) -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String> {
        self.effects.acquire_handoff_retention_guard()
    }

    fn retain_live_browser_for_handoff(
        &mut self,
        expected: &BrowserSessionState,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        self.require_operation()?;
        let records = self
            .store
            .idle_retirement_records()
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        let Some(record) = records.into_iter().find(|record| {
            record
                .live_handoff_scope()
                .is_some_and(|scope| scope.browser == *browser)
        }) else {
            return Ok(());
        };
        let _guard = self
            .effects
            .acquire_handoff_retention_guard()?
            .ok_or("browser_session_idle_readback_required: could not confirm browser cleanup has stopped; inspect service status before reopening this handoff")?;
        let scope = record.live_handoff_scope().unwrap();
        if self.expected.as_ref() != Some(expected)
            || expected.browsers.get(&browser.id) != Some(browser)
            || self.effects.observe_idle_retirement_effect(scope, None) != Ok(false)
        {
            return Err("browser_session_idle_readback_required: could not verify that the original browser is still running; inspect service status before reopening this handoff".into());
        }
        let mut next = record.clone();
        next.retain_live_for_handoff()
            .map_err(|_| "browser_session_idle_readback_required")?;
        self.update_retirement(&record, next)?;
        self.reconcile_native_retirements(expected, Some(&browser.profile_id), None)?;
        if self
            .store
            .idle_retirement_records()
            .map_err(|_| "browser_session_idle_custody_unavailable")?
            .iter()
            .any(|row| row.intent.id == record.intent.id && !row.is_terminal())
        {
            return Err("browser_session_idle_readback_required: the browser is retained but Remote View is not ready; inspect service status before reopening this handoff".into());
        }
        Ok(())
    }

    fn attach_app_browser(
        &mut self,
        request: &BrowserAttachmentRequest,
        profile: &BrowserProfileCatalogEntry,
        desktop: &RemoteViewFixedDesktop,
    ) -> Result<BrowserAttachmentObservation, String> {
        self.require_operation()?;
        let assignment = self
            .assignments
            .get(&desktop.desktop_id)
            .filter(|row| row.generation == desktop.generation)
            .cloned()
            .ok_or("browser_attachment_desktop_observation_unavailable")?;
        self.adapter
            .observe_assignment(&assignment)
            .map_err(|_| "browser_attachment_desktop_stale")?;
        let matches = self
            .adapter
            .windows(&assignment)
            .map_err(|_| "browser_attachment_window_observation_unavailable")?
            .windows
            .iter()
            .any(|window| {
                window.pid == Some(request.process.pid) && window.width > 0 && window.height > 0
            });
        if !matches {
            return Err("browser_attachment_desktop_process_mismatch".into());
        }
        let mut observed = self.effects.attach_app_browser(request, profile, desktop)?;
        self.adapter
            .observe_assignment(&assignment)
            .map_err(|_| "browser_attachment_desktop_changed")?;
        if !self
            .adapter
            .windows(&assignment)
            .map_err(|_| "browser_attachment_window_observation_unavailable")?
            .windows
            .iter()
            .any(|window| {
                window.pid == Some(request.process.pid) && window.width > 0 && window.height > 0
            })
        {
            return Err("browser_attachment_desktop_process_changed".into());
        }
        observed.assignment = Some(assignment);
        Ok(observed)
    }
    fn native_handoff_assignment_target(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
    ) -> Result<RemoteViewApplicationTarget, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        if expected.browsers.get(&target.browser.id) != Some(&target.browser)
            || expected.tabs.get(&target.tab.id) != Some(&target.tab)
            || expected.sessions.get(&target.session.id) != Some(&target.session)
        {
            return Err("remote_view_native_target_changed".into());
        }
        let assignment = published_native_assignment(&mut self.store, target)?;
        self.adapter
            .observe_assignment(&assignment)
            .map(|observed| observed.target)
            .map_err(|error| assignment_read_error("remote_view_native_target_unavailable", error))
    }
    fn native_replacement_assignment_target(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
        recovery: &BrowserRecovery,
    ) -> Result<RemoteViewApplicationTarget, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        if expected.browsers.get(&target.browser.id) != Some(&target.browser)
            || expected.tabs.get(&target.tab.id) != Some(&target.tab)
            || expected.sessions.get(&target.session.id) != Some(&target.session)
        {
            return Err("remote_view_native_target_changed".into());
        }
        let intent = self
            .pending
            .as_ref()
            .filter(|(_, observed)| *observed)
            .map(|(intent, _)| intent.clone())
            .ok_or("remote_view_native_replacement_unobserved")?;
        let launch = &recovery.launch;
        let desktop = launch
            .desktop
            .as_ref()
            .ok_or("remote_view_native_replacement_desktop_missing")?;
        if intent.profile_id != target.browser.profile_id
            || launch.browser_id != target.browser.id
            || desktop.desktop_id != intent.assignment.desktop_id
            || desktop.generation != intent.assignment.generation
        {
            return Err("remote_view_native_replacement_changed".into());
        }
        let claim = self
            .store
            .unpublished_launch_records()
            .map_err(|_| "remote_view_native_replacement_custody_unavailable")?
            .into_iter()
            .find(|claim| claim.intent == intent)
            .ok_or("remote_view_native_replacement_custody_missing")?;
        if claim.validate().is_err()
            || claim.published
            || claim.observed_browser_id.as_deref() != Some(launch.browser_id.as_str())
            || claim.observed_pid != Some(launch.pid)
            || claim.observed_process_identity != launch.process_identity
        {
            return Err("remote_view_native_replacement_changed".into());
        }
        // The original presentation stays published until atomic replacement
        // commit. Only this exact observed launch supplies the readiness target.
        // Native process qualification still independently checks the kernel.
        self.adapter
            .observe_assignment(&intent.assignment)
            .map(|observed| observed.target)
            .map_err(|error| {
                assignment_read_error("remote_view_native_replacement_target_unavailable", error)
            })
    }
    fn register_native_handoff_observation(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
        provider_target: &RemoteViewApplicationTarget,
        target_digest: &str,
        idempotency_key: &str,
    ) -> Result<RemoteViewNativeHandoffObservation, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        if expected.browsers.get(&target.browser.id) != Some(&target.browser)
            || expected.tabs.get(&target.tab.id) != Some(&target.tab)
            || expected.sessions.get(&target.session.id) != Some(&target.session)
        {
            return Err("remote_view_native_target_changed".into());
        }
        let assignment = published_native_assignment(&mut self.store, target)?;
        let observation = self
            .adapter
            .register_native_handoff_for_target(
                &assignment,
                Some(provider_target),
                target_digest.into(),
                idempotency_key.into(),
                300_000,
            )
            .map_err(|error| match error {
                RemoteViewApplicationAdapterError::Response(
                    RemoteViewApplicationResponseError::StaleTarget,
                ) => "remote_view_native_target_changed",
                _ => "remote_view_native_registration_unavailable",
            })?;
        if observation.target != *provider_target {
            return Err("remote_view_native_target_changed".into());
        }
        Ok(observation)
    }

    fn read_retained_native_handoff_use(
        &mut self,
        expected: &BrowserSessionState,
        target: &RemoteViewTabHandoffTarget,
        registered: &RemoteViewNativeHandoffObservation,
    ) -> Result<RemoteViewNativeHandoffUseRead, String> {
        read_native_use(
            &mut self.store,
            &mut self.adapter,
            expected,
            target,
            registered,
        )
    }
    fn observe_native_handoff_use(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
        registered: &RemoteViewNativeHandoffObservation,
    ) -> Result<RemoteViewNativeHandoffUseRead, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        read_native_use(
            &mut self.store,
            &mut self.adapter,
            expected,
            target,
            registered,
        )
    }
    fn reconcile_profile_browser(
        &mut self,
        profile: &BrowserProfileCatalogEntry,
        browser: Option<&ManagedBrowserInstance>,
        tabs: &[ManagedBrowserTab],
        navigation: &[BrowserNavigationRecord],
    ) -> Result<Option<BrowserRecovery>, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?
            .clone();
        self.reconcile_native_retirements(&expected, Some(&profile.id), None)?;
        let (recovered, attachment_error) = match self
            .effects
            .reconcile_profile_browser(profile, browser, tabs, navigation)
        {
            Ok(recovered) => (recovered, None),
            Err(error) if browser.is_none() => (None, Some(error)),
            Err(error) => return Err(error),
        };
        let Some(mut recovered) = recovered else {
            if browser.is_none() {
                let records = self
                    .store
                    .unpublished_launch_records()
                    .map_err(|_| "remote_view_session_launch_readback_required")?;
                let mut claims = records
                    .iter()
                    .filter(|record| record.intent.profile_id == profile.id);
                if let Some(record) = claims.next() {
                    if claims.next().is_some() {
                        return Err("remote_view_session_launch_readback_required: multiple claims for the profile; original launch identity is ambiguous".into());
                    }
                    // An attachment failure can still identify the original claim,
                    // but only the ordinary absence path or manual readback may settle it.
                    if attachment_error
                        .as_deref()
                        .is_none_or(|error| error == "manual_login_launch_readback_required")
                        && self
                            .store
                            .reconcile_absent_initial_launch(record, &expected, profile)
                            .map_err(|_| initial_launch_readback(&record.intent))?
                    {
                        return Ok(None);
                    }
                    return Err(initial_launch_readback(&record.intent));
                }
            }
            return attachment_error.map_or(Ok(None), Err);
        };
        // Physical reuse does not inherit an old presentation location. Join
        // only current native window evidence for this exact browser process.
        recovered.launch.desktop = None;
        if let Ok(inventory) = self.adapter.inventory() {
            let mut matches = Vec::new();
            for assignment in inventory
                .assignments
                .into_iter()
                .filter(|assignment| assignment.state == RemoteViewAssignmentState::Active)
            {
                if self.adapter.windows(&assignment).is_ok_and(|windows| {
                    windows
                        .windows
                        .iter()
                        .any(|window| window.pid == Some(recovered.launch.pid))
                }) {
                    matches.push(assignment);
                }
            }
            if let [assignment] = matches.as_slice() {
                recovered.launch.desktop = Some(RemoteViewFixedDesktop {
                    desktop_id: assignment.desktop_id.clone(),
                    generation: assignment.generation,
                    friendly_route_label: "Existing profile browser".into(),
                });
                self.assignments
                    .insert(assignment.desktop_id.clone(), assignment.clone());
            }
        }
        // Direct process/profile/CDP and native window observations establish
        // the browser we can use now. An interrupted publication is completed
        // with that observation; historical claims never decide permission.
        if let Ok(records) = self.store.unpublished_launch_records() {
            if let Some(record) = records.into_iter().find(|record| {
                record.intent.profile_id == profile.id
                    && record.observed_browser_id.as_deref()
                        == Some(recovered.launch.browser_id.as_str())
                    && record.observed_pid == Some(recovered.launch.pid)
                    && recovered.launch.desktop.as_ref().is_some_and(|desktop| {
                        desktop.desktop_id == record.intent.assignment.desktop_id
                            && desktop.generation == record.intent.assignment.generation
                    })
            }) {
                self.pending = Some((record.intent, true));
            }
        }
        Ok(Some(recovered))
    }

    fn recover_browser(
        &mut self,
        browser: &ManagedBrowserInstance,
        profile: &BrowserProfileCatalogEntry,
        tabs: &[ManagedBrowserTab],
        navigation: &[BrowserNavigationRecord],
    ) -> Result<BrowserRecovery, String> {
        self.recover_browser_with_target(browser, profile, tabs, navigation, None)
    }
    fn recover_browser_at(
        &mut self,
        browser: &ManagedBrowserInstance,
        profile: &BrowserProfileCatalogEntry,
        tabs: &[ManagedBrowserTab],
        navigation: &[BrowserNavigationRecord],
        desktop: &RemoteViewFixedDesktop,
    ) -> Result<BrowserRecovery, String> {
        self.recover_browser_with_target(browser, profile, tabs, navigation, Some(desktop))
    }
    fn select_profile_browser_executable(
        &mut self,
        profile_id: String,
        path: String,
    ) -> Result<(), String> {
        self.effects
            .select_profile_browser_executable(profile_id, path)
    }
    fn select_browser_executable(&mut self, path: String) -> Result<(), String> {
        self.effects.select_browser_executable(path)
    }
    fn resolve_remote_view_tab_view(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
        view: &RemoteViewTabView,
        now_ms: u64,
    ) -> Result<RemoteViewApplicationViewIssuance, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        if expected.browsers.get(&target.browser.id) != Some(&target.browser)
            || expected.tabs.get(&target.tab.id) != Some(&target.tab)
            || expected.sessions.get(&target.session.id) != Some(&target.session)
            || view.idempotency_key.is_empty()
        {
            return Err("remote_view_tab_view_identity_conflict".into());
        }
        if let Some(issuance) = &view.issuance {
            if issuance.grant.expires_at <= now_ms {
                let assignment =
                    remote_view_tab_assignment(&mut self.adapter, &mut self.store, target)?;
                let observed = self
                    .adapter
                    .observe_assignment(&assignment)
                    .map_err(|_| "remote_view_tab_view_resolution_failed")?;
                // Validate the retained issuance at admission time before using
                // its expiry. Revocation and changed target identity fail closed.
                issuance
                    .validate_target(
                        &observed.target,
                        &self.adapter.application,
                        "remote_view",
                        RemoteViewApplicationViewCapability::Control,
                        300,
                        issuance.grant.issued_at,
                    )
                    .map_err(|_| "remote_view_tab_view_issuance_invalid")?;
                return Err("remote_view_tab_view_grant_terminal".into());
            }
            return resolve_published_remote_view_tab_view(
                &mut self.adapter,
                &mut self.store,
                target,
                view,
                now_ms,
            );
        }
        let assignment = remote_view_tab_assignment(&mut self.adapter, &mut self.store, target)?;
        let clock = self.view_clock;
        self.adapter
            .issue_view(
                &assignment,
                RemoteViewApplicationViewOptions {
                    audience: "remote_view".into(),
                    capability: RemoteViewApplicationViewCapability::Control,
                    lifetime_seconds: 300,
                    idempotency_key: view.idempotency_key.clone(),
                },
                || clock.map_or(now_ms, |clock| clock()),
                &mut self.store,
            )
            .map_err(|error| match error {
                RemoteViewApplicationAdapterError::ViewGrantTerminal => {
                    "remote_view_tab_view_grant_terminal".into()
                }
                _ => "remote_view_tab_view_issuance_readback_required".into(),
            })
    }

    fn observe_remote_view_tab_view(
        &mut self,
        target: &RemoteViewTabHandoffTarget,
        issuance: &RemoteViewApplicationViewIssuance,
        now_ms: u64,
    ) -> Result<RemoteViewApplicationViewObservation, String> {
        self.require_operation()?;
        let expected = self
            .expected
            .as_ref()
            .ok_or("remote_view_session_operation_baseline_missing")?;
        if expected.browsers.get(&target.browser.id) != Some(&target.browser)
            || expected.tabs.get(&target.tab.id) != Some(&target.tab)
            || expected.sessions.get(&target.session.id) != Some(&target.session)
        {
            return Err("remote_view_tab_view_identity_conflict".into());
        }
        let assignment = remote_view_tab_assignment(&mut self.adapter, &mut self.store, target)?;
        let clock = self.view_clock;
        self.adapter
            .observe_view(&assignment, &issuance.grant, || {
                clock.map_or(now_ms, |clock| clock())
            })
            .map_err(|_| "remote_view_tab_transport_readback_required".into())
    }

    fn admits_ordinary_sessions(&self) -> bool {
        self.pool.is_some()
    }

    fn remote_view_desktop_candidates(
        &mut self,
    ) -> Result<Option<Vec<RemoteViewDesktopCandidate>>, String> {
        self.require_operation()?;
        let Some(pool) = &self.pool else {
            return Ok(None);
        };
        let prepared = prepare_remote_view_session_pool(&mut self.adapter, &mut self.store, pool)?;
        self.assignments = prepared
            .assignments
            .into_iter()
            .map(|assignment| (assignment.desktop_id.clone(), assignment))
            .collect();
        Ok(Some(prepared.desktops))
    }

    fn remote_view_placement_candidates(
        &mut self,
        placement: &BrowserPlacement,
    ) -> Result<Option<Vec<RemoteViewDesktopCandidate>>, String> {
        self.require_operation()?;
        // Explicit placement reads existing host-owned assignments only. It does
        // not acquire spare capacity or reject a desktop for having app windows.
        let inventory = self
            .adapter
            .inventory()
            .map_err(|_| "browser_placement_inventory_unavailable")?;
        let pool = self
            .pool
            .as_ref()
            .ok_or("browser_placement_provider_unconfigured")?;
        let pool_id = inventory
            .pools
            .iter()
            .find(|candidate| candidate.name == pool.name)
            .ok_or("browser_placement_pool_unavailable")?
            .pool_id
            .clone();
        let requested = match placement {
            BrowserPlacement::Required { desktop } => vec![desktop],
            BrowserPlacement::Preferred {
                desktop,
                alternatives,
            } => std::iter::once(desktop).chain(alternatives).collect(),
        };
        let mut candidates = Vec::new();
        for desktop in requested {
            let Some(assignment) = inventory.assignments.iter().find(|assignment| {
                assignment.pool_id == pool_id
                    && assignment.state == RemoteViewAssignmentState::Active
                    && assignment.desktop_id == desktop.desktop_id
                    && assignment.generation == desktop.generation
            }) else {
                continue;
            };
            if self.adapter.observe_assignment(assignment).is_err() {
                continue;
            }
            self.assignments
                .insert(assignment.desktop_id.clone(), assignment.clone());
            candidates.push(RemoteViewDesktopCandidate {
                ready: true,
                desktop: RemoteViewFixedDesktop {
                    desktop_id: assignment.desktop_id.clone(),
                    friendly_route_label: assignment.desktop_id.clone(),
                    generation: assignment.generation,
                },
            });
        }
        Ok(Some(candidates))
    }

    fn begin_operation(&mut self, expected: &BrowserSessionState) -> Result<(), String> {
        self.begin_operation_scope(expected, true, None)
    }

    fn begin_browser_operation(
        &mut self,
        expected: &BrowserSessionState,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        if expected.browsers.get(&browser.id) != Some(browser) {
            return Err("browser_session_operation_target_changed".into());
        }
        self.begin_operation_scope(expected, true, Some(&browser.profile_id))
    }

    fn begin_retained_observation(
        &mut self,
        expected: &BrowserSessionState,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        self.expected = None;
        self.retained_observation = None;
        if expected.browsers.get(&browser.id) != Some(browser) || self.pending.is_some() {
            return Err("remote_view_session_observation_target_changed".into());
        }
        // Deliberately omit operation settlement, retirement and provider work.
        self.effects.begin_retained_observation(expected, browser)?;
        self.expected = Some(expected.clone());
        self.retained_observation = Some(browser.clone());
        Ok(())
    }
    fn reconcile_retained_browser_close(
        &mut self,
        expected: &BrowserSessionState,
        browser: &ManagedBrowserInstance,
        profile: &BrowserProfileCatalogEntry,
        ended_at_ms: u64,
    ) -> Result<Option<BrowserSessionState>, String> {
        self.require_operation()?;
        if self.expected.as_ref() != Some(expected) || browser.profile_id != profile.id {
            return Err("browser_session_idle_publication_conflict".into());
        }
        let candidate = self.retirements.values().find_map(|record| {
            let [scope] = record.intent.scopes.as_slice() else {
                return None;
            };
            if scope.browser != *browser
                || record.published_state_digest.is_some()
                || !record.has_settled_browser_close(&browser.id)
                || expected.browsers.get(&browser.id) != Some(browser)
                || expected
                    .tabs
                    .values()
                    .filter(|tab| tab.browser_id == browser.id)
                    .count()
                    != scope.tabs.len()
                || scope
                    .tabs
                    .iter()
                    .any(|tab| expected.tabs.get(&tab.id) != Some(tab))
            {
                return None;
            }
            let mut closed = expected.clone();
            closed
                .idle_closed_browsers
                .insert(browser.id.clone(), ended_at_ms);
            record.clone().record_publication(&closed).ok()?;
            Some((record.clone(), closed))
        });
        let Some((mut record, closed)) = candidate else {
            return Ok(None);
        };
        let scope = &record.intent.scopes[0];
        // Settlement is historical evidence. Recheck immutable original exit
        // and the entire profile before publishing that physical projection.
        if self.effects.observe_idle_retirement_effect(scope, None) != Ok(true)
            || self
                .effects
                .prove_recovery_absence(browser, profile)
                .is_err()
        {
            return Err("browser_session_idle_readback_required".into());
        }
        let observed = self
            .adapter
            .reconcile_idle_retirement(&record.intent.provider, record.prepared.as_ref())
            .map_err(|_| "browser_session_idle_readback_required")?;
        self.store
            .publish_idle_retirement_state(
                expected,
                &closed,
                std::slice::from_ref(&record.intent.id),
            )
            .map_err(|_| "browser_session_idle_publication_conflict")?;
        record = self
            .store
            .idle_retirement_records()
            .map_err(|_| "browser_session_idle_custody_unavailable")?
            .into_iter()
            .find(|row| row.intent == record.intent)
            .ok_or("browser_session_idle_readback_required")?;
        let completed = if observed.state == RemoteViewIdleRetirementReceiptState::Completed {
            observed
        } else {
            self.adapter
                .complete_idle_retirement(
                    &record.intent.provider,
                    record
                        .prepared
                        .as_ref()
                        .ok_or("browser_session_idle_readback_required")?,
                    record.has_owner_resolution(),
                )
                .map_err(|_| "browser_session_idle_readback_required")?
        };
        let mut next = record.clone();
        next.record_completed(completed)
            .map_err(|_| "browser_session_idle_readback_required")?;
        self.update_retirement(&record, next)?;
        self.expected = Some(closed.clone());
        Ok(Some(closed))
    }
    fn begin_borrowed_retirement_operation(
        &mut self,
        expected: &BrowserSessionState,
    ) -> Result<(), String> {
        self.begin_operation_scope(expected, false, None)
    }
    fn pending_browser_activity_ids(&self) -> Vec<String> {
        self.activities.iter().cloned().collect()
    }
    fn pending_idle_retirement_ids(&self) -> Vec<String> {
        self.operation_retirements
            .iter()
            .filter(|id| {
                self.retirements.get(*id).is_some_and(|record| {
                    !record.is_terminal() && record.published_state_digest.is_none()
                })
            })
            .cloned()
            .collect()
    }
    fn acknowledge_completed_idle_retirements(&mut self) -> Result<(), String> {
        let records = self
            .store
            .idle_retirement_records()
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        for id in &self.operation_retirements {
            let Some(previous) = self.retirements.get(id) else {
                continue;
            };
            if let Some(completed) = records.iter().find(|record| {
                record.intent.id == *id && previous.acknowledges_completed_publication(record)
            }) {
                self.retirements.insert(id.clone(), completed.clone());
            }
        }
        Ok(())
    }
    fn finish_idle_retirement_publication(&mut self, ids: &[String]) -> Result<(), String> {
        for id in ids {
            let record = self
                .store
                .idle_retirement_records()
                .map_err(|_| "browser_session_idle_custody_unavailable")?
                .into_iter()
                .find(|record| record.intent.id == *id)
                .ok_or("browser_session_idle_custody_unavailable")?;
            if record.published_state_digest.is_none() {
                return Err("browser_session_idle_readback_required".into());
            }
            if record.completed.is_some() {
                if self
                    .retirements
                    .get(id)
                    .is_none_or(|previous| !previous.acknowledges_completed_publication(&record))
                {
                    return Err("browser_session_idle_readback_required".into());
                }
                self.retirements.insert(id.clone(), record);
                continue;
            }
            let completed = self
                .adapter
                .complete_idle_retirement(
                    &record.intent.provider,
                    record
                        .prepared
                        .as_ref()
                        .ok_or("browser_session_idle_readback_required")?,
                    record.has_owner_resolution(),
                )
                .map_err(|_| "browser_session_idle_readback_required")?;
            let mut next = record.clone();
            next.record_completed(completed)
                .map_err(|_| "browser_session_idle_readback_required")?;
            self.update_retirement(&record, next)?;
        }
        Ok(())
    }
    fn pending_launch_intent(&self) -> Option<BrowserLaunchIntent> {
        self.pending
            .as_ref()
            .filter(|(_, observed)| *observed)
            .map(|(intent, _)| intent.clone())
    }
    fn acknowledge_launch_publication(&mut self) {
        if self.pending.as_ref().is_some_and(|(_, observed)| !observed) {
            return;
        }
        self.pending = None;
        self.activities.clear();
        self.expected = None;
        self.effects.acknowledge_launch_publication();
    }
    fn launch_browser(
        &mut self,
        profile: &BrowserProfileCatalogEntry,
        desktop: Option<&RemoteViewFixedDesktop>,
    ) -> Result<BrowserLaunch, String> {
        self.require_operation()?;
        let desktop = desktop.ok_or_else(|| "remote_view_session_desktop_required".to_string())?;
        let assignment = self
            .assignments
            .get(&desktop.desktop_id)
            .filter(|assignment| assignment.generation == desktop.generation)
            .ok_or_else(|| "remote_view_session_assignment_stale".to_string())?
            .clone();
        let intent = BrowserLaunchIntent {
            intent_id: (self.next_intent_id)(),
            profile_id: profile.id.clone(),
            assignment,
        };
        intent
            .validate()
            .map_err(|_| "remote_view_session_intent_invalid".to_string())?;
        self.pending = Some((intent.clone(), false));
        let mut launch = launch_remote_view_browser(
            &mut self.adapter,
            &mut self.store,
            &mut self.effects,
            &intent,
            self.expected.as_ref().expect("qualified baseline"),
            profile,
        )
        .map_err(|error| match error {
            RemoteViewBrowserLaunchError::Preflight(reason) => {
                // No durable claim or process effect exists for this attempt.
                self.pending = None;
                reason
            }
            _ => self
                .store
                .unpublished_launch_records()
                .ok()
                .and_then(|records| {
                    let mut matches = records
                        .iter()
                        .filter(|record| record.intent.profile_id == profile.id);
                    let record = matches.next()?;
                    matches
                        .next()
                        .is_none()
                        .then(|| initial_launch_readback(&record.intent))
                })
                .unwrap_or_else(|| "remote_view_session_launch_readback_required".into()),
        })?;
        // Preserve the selected descriptive label for the ordinary manager's
        // full-value comparison. Coordinator custody already qualified UUID and
        // lifecycle generation; the label supplies no placement authority.
        launch.desktop = Some(desktop.clone());
        self.pending = Some((intent, true));
        Ok(launch)
    }
    fn browser_is_live(&mut self, browser: &ManagedBrowserInstance) -> Result<bool, String> {
        if self.retained_observation.is_some() {
            self.require_retained_browser(browser)?;
        } else {
            self.require_operation()?;
        }
        self.effects.browser_is_live(browser)
    }
    fn permits_idle_browser_close(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<bool, String> {
        Ok(self.idle_browser_close_holds(browser)?.is_empty())
    }
    fn idle_browser_close_holds(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<Vec<crate::BrowserRetentionHold>, String> {
        self.require_operation()?;
        // Provider idleness cannot override current controller or operation custody.
        let holds = self.effects.idle_browser_close_holds(browser)?;
        if !holds.is_empty()
            || self.pool.is_none()
            || self.borrows_browser_without_native_desktop(browser)
        {
            return Ok(holds);
        }
        let assignment = self
            .store
            .published_launch_assignment(browser)
            .map_err(|_| "browser_session_idle_custody_unavailable")?;
        let observation = self
            .adapter
            .observe_idle(&assignment)
            .map_err(|_| "browser_session_idle_viewer_observation_unavailable")?;
        Ok(if observation.viewer_active {
            vec![crate::BrowserRetentionHold::browser(
                browser,
                "browser_session_idle_viewer_active",
                "Close the active viewer or wait for the viewer to disconnect.",
            )]
        } else {
            Vec::new()
        })
    }
    fn idle_browser_is_empty(&mut self, browser: &ManagedBrowserInstance) -> Result<bool, String> {
        self.require_operation()?;
        self.effects.idle_browser_is_empty(browser)
    }
    fn close_empty_browser(&mut self, browser: &ManagedBrowserInstance) -> Result<(), String> {
        self.require_operation()?;
        if self.retirements.values().any(|record| {
            !record.is_terminal()
                && record
                    .intent
                    .scopes
                    .iter()
                    .any(|scope| scope.browser.id == browser.id)
        }) {
            return self.close_browser(browser);
        }
        self.effects.close_empty_browser(browser)
    }
    fn acquire_profile_cleanup_guard(
        &mut self,
        allocation: &crate::ManagedDisposableProfile,
    ) -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String> {
        self.require_operation()?;
        self.effects.acquire_profile_cleanup_guard(allocation)
    }
    fn take_idle_retirement_holds(&mut self) -> Vec<crate::BrowserRetentionHold> {
        std::mem::take(&mut self.idle_retirement_holds)
    }
    fn acquire_idle_retirement_guard(
        &mut self,
        browsers: &[ManagedBrowserInstance],
    ) -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String> {
        self.require_operation()?;
        let publication_before = self.operation_retirements.clone();
        let result = self.qualify_idle_viewers(browsers, |effects| {
            effects.acquire_idle_retirement_guard(browsers)
        });
        if !matches!(&result, Ok(Some(_))) {
            // Retain every durable attempt/fence, but an unqualified scope must
            // not join another browser's atomic state publication.
            self.operation_retirements = publication_before;
        }
        result
    }
    fn acquire_disposable_retirement_guard(
        &mut self,
        allocations: &[crate::ManagedDisposableProfile],
        browsers: &[ManagedBrowserInstance],
    ) -> Result<Option<Box<dyn BrowserIdleRetirementGuard>>, String> {
        self.require_operation()?;
        let publication_before = self.operation_retirements.clone();
        let result = self.qualify_idle_viewers(browsers, |effects| {
            effects.acquire_disposable_retirement_guard(allocations, browsers)
        });
        if !matches!(&result, Ok(Some(_))) {
            self.operation_retirements = publication_before;
        }
        result
    }
    fn dispatch_graceful_browser_close(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        self.require_operation()?;
        if browser.cdp_endpoint.is_empty() {
            self.refresh_manual_native_context(browser)?;
        }
        self.effects.dispatch_graceful_browser_close(browser)
    }
    fn close_browser_for_operator(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<(), String> {
        self.require_operation()?;
        if !browser.cdp_endpoint.is_empty() {
            return self.close_browser(browser);
        }
        self.require_clear_profile_custody(&browser.profile_id)?;
        let identity = self
            .store
            .published_launch_process_identity(browser)
            .map_err(|_| "browser_lifecycle_original_identity_unavailable")?
            .ok_or("browser_lifecycle_original_identity_missing")?;
        let scope = BrowserIdleRetirementScope {
            browser: browser.clone(),
            process_identity: Some(identity),
            tabs: Vec::new(),
        };
        if self.effects.observe_idle_retirement_effect(&scope, None)? {
            return Ok(());
        }
        // Reuse original-kernel process termination, not WM_DELETE_WINDOW.
        // This separate explicit close keeps its own durable intent and never
        // replays or clears an earlier uncertain window-close operation.
        self.with_browser_activity(browser, |effects| {
            effects.terminate_original_browser(&scope)?;
            if !effects.observe_idle_retirement_effect(&scope, None)? {
                return Err("browser_lifecycle_process_exit_unproven".into());
            }
            Ok(())
        })
    }
    fn close_browser(&mut self, browser: &ManagedBrowserInstance) -> Result<(), String> {
        self.require_operation()?;
        let effect = BrowserIdleRetirementEffect::CloseBrowser {
            browser_id: browser.id.clone(),
        };
        let (record, apply) = self.begin_retirement_effect(browser, effect.clone())?;
        if apply {
            if let Some(record) = record.as_ref() {
                let scope = record
                    .intent
                    .scopes
                    .iter()
                    .find(|scope| scope.browser.id == browser.id)
                    .ok_or("browser_session_idle_custody_identity_changed")?;
                match self.effects.apply_idle_retirement_effect(scope, None) {
                    Err(error)
                        if matches!(
                            error.as_str(),
                            "browser_session_idle_live_targets"
                                | "browser_session_idle_inventory_unavailable"
                        ) =>
                    {
                        let mut deferred = record.clone();
                        deferred
                            .defer_unattempted_browser_close(&effect)
                            .map_err(|_| "browser_session_idle_readback_required")?;
                        self.update_retirement(record, deferred)?;
                        self.operation_retirements.remove(&record.intent.id);
                        return Err(error);
                    }
                    outcome => outcome?,
                }
            } else {
                self.refresh_manual_native_context(browser)?;
                self.effects.close_browser(browser)?;
            }
        }
        if let Some(record) = record {
            self.settle_retirement_effect(record, &effect)?;
        }
        Ok(())
    }
    fn acquire_initial_tab(
        &mut self,
        browser: &ManagedBrowserInstance,
        attributed_target_ids: &[String],
    ) -> Result<BrowserTabAcquisition, String> {
        self.require_operation()?;
        self.with_browser_activity(browser, |effects| {
            effects.acquire_initial_tab(browser, attributed_target_ids)
        })
    }
    fn acquire_session_initial_tab(
        &mut self,
        browser: &ManagedBrowserInstance,
        profile: &BrowserProfileCatalogEntry,
        session: &ManagedBrowserSession,
        attributed_target_ids: &[String],
    ) -> Result<BrowserTabAcquisition, String> {
        self.require_operation()?;
        self.with_browser_activity(browser, |effects| {
            effects.acquire_session_initial_tab(browser, profile, session, attributed_target_ids)
        })
    }
    fn create_tab(
        &mut self,
        browser: &ManagedBrowserInstance,
    ) -> Result<BrowserTabAcquisition, String> {
        self.require_operation()?;
        self.with_browser_activity(browser, |effects| effects.create_tab(browser))
    }
    fn close_tab(
        &mut self,
        browser: &ManagedBrowserInstance,
        tab: &ManagedBrowserTab,
    ) -> Result<(), String> {
        self.require_operation()?;
        let effect = BrowserIdleRetirementEffect::CloseTab {
            browser_id: browser.id.clone(),
            tab_id: tab.id.clone(),
            target_id: tab.target_id.clone(),
        };
        let (record, apply) = self.begin_retirement_effect(browser, effect.clone())?;
        if apply {
            if let Some(record) = record.as_ref() {
                let scope = record
                    .intent
                    .scopes
                    .iter()
                    .find(|scope| scope.browser.id == browser.id)
                    .ok_or("browser_session_idle_custody_identity_changed")?;
                self.effects
                    .apply_idle_retirement_effect(scope, Some(tab))?;
            } else {
                self.refresh_manual_native_context(browser)?;
                self.effects.close_tab(browser, tab)?;
            }
        }
        if let Some(record) = record {
            self.settle_retirement_effect(record, &effect)?;
        }
        Ok(())
    }
    fn expire_tab(
        &mut self,
        browser: &ManagedBrowserInstance,
        tab: &ManagedBrowserTab,
        now_ms: u64,
    ) -> Result<bool, BrowserTabExpiryError> {
        self.require_operation()?;
        if self
            .retirements
            .values()
            .any(|record| record.has_conflicting_tab_effect(&browser.id, &tab.id))
        {
            return Err("browser_session_idle_readback_required".to_string().into());
        }
        self.refresh_manual_native_context(browser)?;
        self.effects.expire_tab(browser, tab, now_ms)
    }
    fn navigate(
        &mut self,
        browser: &ManagedBrowserInstance,
        tab: &ManagedBrowserTab,
        url: &str,
    ) -> Result<(), String> {
        self.require_operation()?;
        self.with_browser_activity(browser, |effects| effects.navigate(browser, tab, url))
    }
    fn focus_browser(
        &mut self,
        browser: &ManagedBrowserInstance,
        tab: Option<&ManagedBrowserTab>,
    ) -> Result<(), String> {
        self.require_operation()?;
        self.require_clear_profile_custody(&browser.profile_id)?;
        let desktop = browser
            .desktop
            .as_ref()
            .ok_or("remote_view_focus_desktop_missing")?;
        let assignment = self
            .store
            .published_presentation_assignment(browser)
            .map_err(|_| "remote_view_focus_launch_custody_unavailable")?;
        if assignment.desktop_id != desktop.desktop_id
            || assignment.generation != desktop.generation
        {
            return Err("remote_view_focus_assignment_conflict".into());
        }
        // CDP selects the addressed target. Provider observations then fence the
        // current desktop generations and prove the owned process is foreground.
        // This is window proof only; it does not establish viewer connectivity.
        self.refresh_manual_native_context(browser)?;
        self.with_browser_activity(browser, |effects| effects.focus_browser(browser, tab))?;
        let windows = self.adapter.windows(&assignment).map_err(|error| {
            assignment_read_error("remote_view_focus_window_readback_required", error)
        })?;
        let count = windows
            .windows
            .iter()
            .filter(|window| {
                window.pid == Some(browser.pid)
                    && window.active
                    && window.width > 0
                    && window.height > 0
            })
            .count();
        if browser.pid == 0 || count != 1 {
            return Err("remote_view_focus_owned_window_unproven".into());
        }
        Ok(())
    }
    fn allocate_disposable_profile(
        &mut self,
        policy: &BrowserDisposableProfilePolicy,
        allocation_id: &str,
        session_name: &str,
    ) -> Result<BrowserProfileCatalogEntry, String> {
        self.require_operation()?;
        self.effects
            .allocate_disposable_profile(policy, allocation_id, session_name)
    }
    fn delete_disposable_profile(
        &mut self,
        allocation: &ManagedDisposableProfile,
    ) -> Result<(), String> {
        self.require_operation()?;
        self.effects.delete_disposable_profile(allocation)
    }
    fn disposable_profile_size_bytes(
        &mut self,
        allocation: &ManagedDisposableProfile,
    ) -> Result<u64, String> {
        self.require_operation()?;
        self.effects.disposable_profile_size_bytes(allocation)
    }
}

impl<
        E: ManagedBrowserCommandEffects,
        T: RemoteViewApplicationTransport,
        S: BrowserLaunchCustodyStore + BrowserIdleRetirementCustodyStore,
    > ManagedBrowserCommandEffects for RemoteViewSessionEffects<E, T, S>
{
    fn execute_command(
        &mut self,
        browser: &ManagedBrowserInstance,
        tab: &ManagedBrowserTab,
        session_id: &str,
        session_name: &str,
        command: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        if self.retained_observation.is_some() {
            self.require_retained_browser(browser)?;
            let expected = self.expected.as_ref().expect("qualified observation");
            let task = expected
                .sessions
                .get(session_id)
                .ok_or("remote_view_session_observation_target_changed")?;
            if command["action"] != "url"
                || command["hostControlFreshObservation"] != true
                || command["retainedTaskOnly"] != true
                || !command["hostControlReturnObservation"].is_object()
                || task.browser_id != browser.id
                || task.name != session_name
                || task.current_tab_id.as_deref() != Some(tab.id.as_str())
                || expected.tabs.get(&tab.id) != Some(tab)
                || tab.browser_id != browser.id
                || command["targetId"] != tab.target_id
            {
                return Err("remote_view_session_observation_scope_only".into());
            }
            // Host and runtime owner independently verify the signed proof.
            // This exact read creates no launch, activity or retirement record.
            return self
                .effects
                .execute_command(browser, tab, session_id, session_name, command);
        }
        self.require_operation()?;
        self.with_browser_activity(browser, |effects| {
            effects.execute_command(browser, tab, session_id, session_name, command)
        })
    }
}

// Native observation operations verify this exact assignment with Remote View.
fn read_native_use<T: RemoteViewApplicationTransport>(
    store: &mut impl BrowserLaunchCustodyStore,
    adapter: &mut RemoteViewApplicationAdapter<T>,
    expected: &BrowserSessionState,
    target: &RemoteViewTabHandoffTarget,
    registered: &RemoteViewNativeHandoffObservation,
) -> Result<RemoteViewNativeHandoffUseRead, String> {
    if expected.browsers.get(&target.browser.id) != Some(&target.browser)
        || expected.tabs.get(&target.tab.id) != Some(&target.tab)
        || expected.sessions.get(&target.session.id) != Some(&target.session)
    {
        return Err("remote_view_native_target_changed".into());
    }
    let assignment = published_native_assignment(store, target)?;
    adapter
        .observe_native_handoff_use_state(&assignment, registered)
        .map_err(|_| "remote_view_native_use_unavailable".into())
}

fn published_native_assignment(
    store: &mut impl BrowserLaunchCustodyStore,
    target: &RemoteViewTabHandoffTarget,
) -> Result<RemoteViewAssignmentRecord, String> {
    let desktop = target
        .browser
        .desktop
        .as_ref()
        .ok_or("remote_view_tab_view_desktop_missing")?;
    let assignment = store
        .published_presentation_assignment(&target.browser)
        .map_err(|_| "remote_view_tab_view_launch_custody_unavailable")?;
    if assignment.desktop_id != desktop.desktop_id
        || assignment.generation != desktop.generation
        || assignment.state != RemoteViewAssignmentState::Active
    {
        return Err("remote_view_tab_view_assignment_conflict".into());
    }
    Ok(assignment)
}

fn remote_view_tab_assignment<T: RemoteViewApplicationTransport>(
    adapter: &mut RemoteViewApplicationAdapter<T>,
    store: &mut impl BrowserLaunchCustodyStore,
    target: &RemoteViewTabHandoffTarget,
) -> Result<RemoteViewAssignmentRecord, String> {
    let desktop = target
        .browser
        .desktop
        .as_ref()
        .ok_or("remote_view_tab_view_desktop_missing")?;
    let inventory = adapter
        .inventory()
        .map_err(|_| "remote_view_tab_view_inventory_unavailable")?;
    let matching = inventory
        .assignments
        .iter()
        .filter(|assignment| {
            assignment.desktop_id == desktop.desktop_id
                && assignment.generation == desktop.generation
                // Released history cannot provide current presentation custody.
                && assignment.state == RemoteViewAssignmentState::Active
        })
        .collect::<Vec<_>>();
    let assignment = match matching.as_slice() {
        [assignment] => (*assignment).clone(),
        _ => return Err("remote_view_tab_view_assignment_unavailable".into()),
    };
    let published = store
        .published_presentation_assignment(&target.browser)
        .map_err(|_| "remote_view_tab_view_launch_custody_unavailable")?;
    if assignment != published {
        return Err("remote_view_tab_view_assignment_conflict".into());
    }
    Ok(assignment)
}

/// Refresh one already-published presentation without issuing or persisting a
/// new grant. Authenticated presentation endpoints use this read-only path.
pub fn resolve_published_remote_view_tab_view<T: RemoteViewApplicationTransport>(
    adapter: &mut RemoteViewApplicationAdapter<T>,
    store: &mut impl BrowserLaunchCustodyStore,
    target: &RemoteViewTabHandoffTarget,
    view: &RemoteViewTabView,
    now_ms: u64,
) -> Result<RemoteViewApplicationViewIssuance, String> {
    if view.issuance.is_none() {
        return Err("remote_view_tab_view_unpublished".into());
    }
    let assignment = remote_view_tab_assignment(adapter, store, target)?;
    if let Some(issuance) = &view.issuance {
        // The durable view binds the client request to this exact issuance.
        // Provider grant keys are registration-scoped opaque identities and
        // cannot be compared with the original client mutation key.
        let resolved = adapter
            .resolve_view(&assignment, &issuance.grant, || now_ms, false)
            .map_err(|_| "remote_view_tab_view_resolution_failed")?;
        issuance
            .validate_target(
                &resolved.request.target,
                &resolved.request.application,
                "remote_view",
                RemoteViewApplicationViewCapability::Control,
                300,
                now_ms,
            )
            .map_err(|_| "remote_view_tab_view_issuance_invalid")?;
        return Ok(issuance.clone());
    }
    Err("remote_view_tab_view_unpublished".into())
}

impl<
        E: BrowserSessionEffects + RemoteViewBrowserProcessEffects,
        T: RemoteViewApplicationTransport,
        S: BrowserLaunchCustodyStore + RemoteViewPoolRequestStore + BrowserIdleRetirementCustodyStore,
    > RemoteViewSessionEffects<E, T, S>
{
    /// Share the persisted independent-launch cursor after pool vacancy filtering.
    fn select_recovery_desktop(
        &self,
        candidates: &[RemoteViewDesktopCandidate],
    ) -> Result<RemoteViewFixedDesktop, String> {
        let ready = candidates
            .iter()
            .filter(|candidate| candidate.ready)
            .collect::<Vec<_>>();
        let last = self
            .expected
            .as_ref()
            .and_then(|state| state.last_remote_view_desktop_id.as_ref());
        let index = last
            .and_then(|last| {
                ready
                    .iter()
                    .position(|candidate| &candidate.desktop.desktop_id == last)
            })
            .map_or(0, |index| (index + 1) % ready.len());
        ready
            .get(index)
            .map(|candidate| candidate.desktop.clone())
            .ok_or_else(|| "browser_session_recovery_desktop_unavailable".into())
    }

    fn recover_browser_with_target(
        &mut self,
        browser: &ManagedBrowserInstance,
        profile: &BrowserProfileCatalogEntry,
        tabs: &[ManagedBrowserTab],
        navigation: &[BrowserNavigationRecord],
        target: Option<&RemoteViewFixedDesktop>,
    ) -> Result<BrowserRecovery, String> {
        self.require_operation()?;
        self.effects
            .prove_recovery_absence(browser, profile)
            .map_err(|_| "browser_session_recovery_absence_unproven")?;
        // A missing local executable is an actionable selection problem, not
        // an uncertain launch. Check it before custody or provider mutation.
        self.effects.preflight_launch(profile)?;
        // Startup may have observed this profile live. Recheck its interrupted
        // launches when absence becomes provable in a long-lived host, before
        // reserving a replacement. No other profile's custody is changed.
        let expected = self.expected.as_ref().expect("qualified baseline");
        for claim in self
            .store
            .unpublished_launch_records()
            .map_err(|_| "browser_session_recovery_readback_required")?
            .into_iter()
            .filter(|claim| claim.intent.profile_id == profile.id)
        {
            let mut observed = browser.clone();
            if let Some(pid) = claim.observed_pid {
                observed.pid = pid;
            }
            self.effects
                .prove_recovery_absence(&observed, profile)
                .map_err(|_| "browser_session_recovery_absence_unproven")?;
            self.store
                .reconcile_absent_recovery(&claim, expected, browser)
                .map_err(|_| "browser_session_recovery_readback_required")?;
        }
        let (mut assignment, mut desktop) = if let Some(desktop) = target {
            let placement = BrowserPlacement::Required {
                desktop: BrowserDesktopBinding {
                    desktop_id: desktop.desktop_id.clone(),
                    generation: desktop.generation,
                },
            };
            let candidates = self
                .remote_view_placement_candidates(&placement)?
                .ok_or("browser_reconnect_recovery_target_unavailable")?;
            if !candidates.iter().any(|c| {
                c.ready
                    && c.desktop.desktop_id == desktop.desktop_id
                    && c.desktop.generation == desktop.generation
            }) {
                return Err("browser_reconnect_recovery_target_unavailable".into());
            }
            let assignment = self
                .assignments
                .get(&desktop.desktop_id)
                .filter(|a| a.generation == desktop.generation)
                .cloned()
                .ok_or("browser_reconnect_recovery_target_unavailable")?;
            (assignment, desktop.clone())
        } else if let Some(desktop) = browser.desktop.as_ref().filter(|_| self.pool.is_none()) {
            // Fixed-assignment adapters have no pool allocator to consult.
            let assignment = self
                .store
                .published_launch_assignment(browser)
                .map_err(|_| "browser_session_recovery_prior_custody_unavailable")?;
            (assignment, desktop.clone())
        } else {
            // A replacement is fresh process demand after positive absence,
            // even when its logical browser retains an older assignment.
            let pool = self
                .pool
                .as_ref()
                .ok_or("browser_session_recovery_pool_missing")?;
            let prepared =
                prepare_remote_view_session_pool(&mut self.adapter, &mut self.store, pool)?;
            let desktop = self.select_recovery_desktop(&prepared.desktops)?;
            let assignment = prepared
                .assignments
                .into_iter()
                .find(|assignment| {
                    assignment.desktop_id == desktop.desktop_id
                        && assignment.generation == desktop.generation
                })
                .ok_or("browser_session_recovery_assignment_unavailable")?;
            (assignment, desktop)
        };
        if assignment.desktop_id != desktop.desktop_id
            || assignment.generation != desktop.generation
        {
            return Err("browser_session_recovery_assignment_conflict".into());
        }
        if self
            .store
            .assignment_release_confirmed(&assignment)
            .map_err(|_| "browser_session_recovery_prior_custody_unavailable")?
        {
            if target.is_some() {
                return Err("browser_reconnect_recovery_target_released".into());
            }
            let pool = self
                .pool
                .as_ref()
                .ok_or("browser_session_recovery_pool_missing")?;
            let prepared =
                prepare_remote_view_session_pool(&mut self.adapter, &mut self.store, pool)?;
            desktop = self.select_recovery_desktop(&prepared.desktops)?;
            assignment = prepared
                .assignments
                .into_iter()
                .find(|assignment| {
                    assignment.desktop_id == desktop.desktop_id
                        && assignment.generation == desktop.generation
                })
                .ok_or("browser_session_recovery_assignment_unavailable")?;
        }
        let mut intent = BrowserLaunchIntent {
            intent_id: (self.next_intent_id)(),
            profile_id: profile.id.clone(),
            assignment,
        };
        // Provider read failures precede process admission. No launch intent
        // should survive when recovery never reached a process effect.
        let environment = match self.adapter.launch_environment(&intent.assignment) {
            Ok(environment) => environment,
            Err(error) => {
                let unavailable =
                    || format!("browser_session_recovery_environment_unavailable:{error:?}");
                // Denial alone is not release evidence. Require current validated
                // owner inventory and every original assignment identity field.
                // An explicit recovery target never silently moves elsewhere.
                if target.is_some() {
                    return Err(unavailable());
                }
                let inventory = self.adapter.inventory().map_err(|_| unavailable())?;
                let mut released = intent.assignment.clone();
                released.state = RemoteViewAssignmentState::Released;
                if !inventory.assignments.contains(&released) {
                    return Err(unavailable());
                }
                self.store
                    .retain_owner_released_assignment(
                        browser,
                        self.expected.as_ref().expect("qualified baseline"),
                        &released,
                    )
                    .map_err(|_| "browser_session_recovery_prior_custody_unavailable")?;
                let pool = self
                    .pool
                    .as_ref()
                    .ok_or("browser_session_recovery_pool_missing")?;
                let prepared =
                    prepare_remote_view_session_pool(&mut self.adapter, &mut self.store, pool)?;
                desktop = self.select_recovery_desktop(&prepared.desktops)?;
                intent.assignment = prepared
                    .assignments
                    .into_iter()
                    .find(|assignment| {
                        assignment.desktop_id == desktop.desktop_id
                            && assignment.generation == desktop.generation
                    })
                    .ok_or("browser_session_recovery_assignment_unavailable")?;
                // A single read-only preflight on the qualified replacement.
                // Process custody and launch admission still follow below.
                self.adapter
                    .launch_environment(&intent.assignment)
                    .map_err(|error| {
                        format!("browser_session_recovery_environment_unavailable:{error:?}")
                    })?
            }
        };
        let observation = self
            .adapter
            .observe_assignment(&intent.assignment)
            .map_err(|_| "browser_session_recovery_assignment_unavailable")?;
        environment
            .validate_observation(&observation, &intent.assignment)
            .map_err(|_| "browser_session_recovery_assignment_conflict")?;
        match self
            .store
            .admit_recovery_launch_intent(
                &intent,
                self.expected.as_ref().expect("qualified baseline"),
                browser,
            )
            .map_err(|_| "browser_session_recovery_custody_conflict")?
        {
            LaunchCustodyAdmission::New => (),
            LaunchCustodyAdmission::Existing(_) => {
                return Err(launch_readback(
                    "browser_session_recovery_readback_required",
                    &intent,
                ));
            }
        }
        self.pending = Some((intent.clone(), false));
        let mut launch = self
            .effects
            .recover_launch(browser, profile, &intent, environment, &observation)
            .map_err(|_| {
                launch_readback("browser_session_recovery_launch_readback_required", &intent)
            })?;
        if launch.browser_id != browser.id {
            return Err("browser_session_recovery_identity_conflict".into());
        }
        launch.desktop = Some(desktop.clone());
        self.store
            .observe_launch_intent(&intent, &launch)
            .map_err(|_| {
                launch_readback(
                    "browser_session_recovery_observation_readback_required",
                    &intent,
                )
            })?;
        let mut restored_browser = browser.clone();
        restored_browser.pid = launch.pid;
        restored_browser.cdp_endpoint = launch.cdp_endpoint.clone();
        restored_browser.desktop = launch.desktop.clone();
        let mut target_ids = BTreeMap::new();
        if launch.cdp_endpoint.is_empty() {
            // Native routing handles denote the common browser context, never
            // invented CDP pages. No old website navigation is replayed.
            for tab in tabs {
                target_ids.insert(
                    tab.id.clone(),
                    format!("native-context:{}:{}", browser.id, tab.id),
                );
            }
            self.pending = Some((intent, true));
            return Ok(BrowserRecovery { launch, target_ids });
        }
        // Custody remains unpublished throughout restoration. A crash or failed
        // restoration cannot authorize another process or duplicate tab replay.
        for tab in tabs {
            let url = navigation
                .iter()
                .filter(|row| {
                    row.tab_id == tab.id
                        && row.session_id == tab.session_id
                        && row.browser_id == browser.id
                })
                .max_by_key(|row| row.visited_at_ms)
                .map(|row| row.url.as_str());
            let attributed = target_ids.values().cloned().collect::<Vec<_>>();
            let acquired =
                self.effects
                    .acquire_recovery_tab(&restored_browser, &attributed, url)?;
            // Chrome restored this document from the same profile. Navigation
            // would replace its current page and could repeat a website action.
            if acquired.source != BrowserTabSource::Bootstrap {
                let mut restored_tab = tab.clone();
                restored_tab.target_id = acquired.target_id.clone();
                self.effects.navigate(
                    &restored_browser,
                    &restored_tab,
                    url.unwrap_or("about:blank"),
                )?;
            }
            target_ids.insert(tab.id.clone(), acquired.target_id);
        }
        self.pending = Some((intent, true));
        Ok(BrowserRecovery { launch, target_ids })
    }
}

fn initial_launch_readback(intent: &BrowserLaunchIntent) -> String {
    launch_readback("remote_view_session_launch_readback_required", intent)
}

fn launch_readback(code: &str, intent: &BrowserLaunchIntent) -> String {
    format!(
        "{code}: profileId={}; launchId={}; inspect with browser_command action=launch_status params.launchId={}",
        intent.profile_id, intent.intent_id, intent.intent_id
    )
}

#[cfg(test)]
mod assignment_read_tests {
    use super::*;

    #[test]
    fn assignment_observation_keeps_only_known_delay_codes_on_bad_request() {
        for code in [
            "remote_view_native_target_unavailable",
            "remote_view_native_replacement_target_unavailable",
            "remote_view_focus_window_readback_required",
        ] {
            for (status, cause, include) in [
                (400, "viewer_mapping_pending", true),
                (400, "verification_overdue", true),
                (500, "viewer_mapping_pending", false),
                (400, "private", false),
            ] {
                let error = RemoteViewApplicationTransportError::OwnerFailure { status, cause };
                let expected = if include {
                    format!("{code}:{cause}")
                } else {
                    code.to_owned()
                };
                assert_eq!(assignment_read_error(code, error.into()), expected);
            }
        }
    }
}
